use super::{Diagnostic, Vector};
use lycoris_formats::reader::Reader;
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub const PAYLOAD_BYTES: usize = 0x250;

pub const VERSION: u8 = 6;

/// Field offsets inside an SSF particle record.
pub mod offsets {

    pub const INHERIT_NODE: usize = 0x00;

    pub const PARTNER_NODE: usize = 0x04;
    pub const LINK_NODE: usize = 0x08;
    pub const LINK_ENABLE: usize = 0x78;
    pub const LINK_COUNT: usize = 0x79;

    pub const REPEAT_NODE: usize = 0x0c;

    pub const NODE: usize = 0x10;

    pub const POOL_SIZE: usize = 0x18;

    pub const CONNECTION: usize = 0x1c;

    pub const RENDERER: usize = 0x1d;

    pub const WIDTH: usize = 0x20;

    pub const EXTEND_LINE: usize = 0x24;

    pub const TAIL_ALPHA_STEP: usize = 0x34;

    pub const KIND: usize = 0x1e;

    pub const LIGHT_ENABLE: usize = 0x2e;

    pub const LIGHT_RATE: usize = 0x58;

    pub const TOGETHER: usize = 0x31;

    pub const TEXTURE_ID: usize = 0x32;

    pub const LIFE_MODE: usize = 0x68;

    pub const FOLLOW_NODE: usize = 0x6b;
    /// `+0x6D`: arms the engine's clip-out freeze.
    pub const CLIP_OUT_FREEZE: usize = 0x6d;
    /// `+0x6E`: paint bucket for the engine's draw.
    pub const LAYER: usize = 0x6e;

    pub const INHERIT_ENABLE: usize = 0x6f;

    pub const INHERIT_COUNT: usize = 0x70;

    pub const INHERIT_FLAG_BITS: [usize; 4] = [0x71, 0x72, 0x73, 0x74];

    pub const REPEAT_ENABLE: usize = 0x81;

    pub const REPEAT_COUNT: usize = 0x82;

    pub const REPEAT_FLAG_BITS: [usize; 4] = [0x83, 0x84, 0x85, 0x86];

    pub const MOTION_OFFSET_ENABLE: usize = 0x87;
    pub const SPREAD_BIRTHS: usize = 0x88;
    pub const MOTION_OFFSET: usize = 0x8c;
    pub const VELOCITY_INHERIT: usize = 0x138;
    pub const VELOCITY_INHERIT_ENABLE: usize = 0x13d;

    pub const REPEAT_CYCLE: usize = 0x90;

    pub const REPEAT_SPEED_RATE: usize = 0x94;

    pub const RANGE_MODE: usize = 0x75;

    pub const ANGLE_RADIUS_ENABLE: usize = 0x76;

    pub const LIFE_PARAM: usize = 0x98;
    /// `+0xA0`: seconds an armed engine runs while culled.
    pub const CLIP_OUT_GRACE: usize = 0xa0;

    pub const RATE: usize = 0xa4;

    pub const RATE_PERCENT: usize = 0xa8;
    /// `+0xAC`..`+0xB4`: the emitter's emission extent.
    pub const EXTENT: usize = 0xac;
    /// `+0xB8`: the emitter's shaping constant.
    pub const FALLOFF: usize = 0xb8;

    pub const MESH_NORMAL_PUSH: usize = 0xe4;

    pub const LAUNCH_MODE: usize = 0xe9;
    /// `+0xEC`/`+0xF8`: the emitter's launch base and range.
    pub const LAUNCH_BASE: usize = 0xec;
    pub const LAUNCH_RANGE: usize = 0xf8;
    /// `+0x104`..`+0x10C`: the scalar launch arguments modes 3/4/5/7 take.
    pub const LAUNCH_SCALARS: usize = 0x104;

    pub const ACCEL_MODE: usize = 0x140;
    pub const ACCEL_BASE: usize = 0x144;
    pub const ACCEL_RANGE: usize = 0x150;

    pub const ACCEL_INCREASE: usize = 0x15c;
    /// `+0x143`: the emitter's colour mode.
    pub const COLOUR_MODE: usize = 0x143;
    pub const COLOUR: usize = 0x188;
    pub const COLOUR_RANGE: usize = 0x198;

    pub const ROTATION_MODE: usize = 0x1a8;
    pub const ROTATION_SPEED_MODE: usize = 0x1a9;
    pub const SCALE_MODE: usize = 0x1aa;
    pub const SCALE_SPEED_MODE: usize = 0x1ab;
    pub const ROTATION: usize = 0x1ac;
    pub const ROTATION_RANGE: usize = 0x1b0;
    pub const ROTATION_SPEED: usize = 0x1b4;
    pub const ROTATION_SPEED_RANGE: usize = 0x1b8;
    pub const SCALE: usize = 0x1bc;
    pub const SCALE_RANGE: usize = 0x1c0;
    pub const SCALE_SPEED: usize = 0x1c4;
    pub const SCALE_SPEED_RANGE: usize = 0x1c8;

    pub const COLOUR_SPEED_MODE: usize = 0x1cc;
    /// `+0x1CD`: constant or relative-to-initial-speed colour acceleration.
    pub const COLOUR_ACCEL_MODE: usize = 0x1cd;
    /// `+0x1CE`: version, must be 6.
    pub const VERSION: usize = 0x1ce;

    pub const EMITTER_LIFE_ENABLE: usize = 0x1cf;
    /// `+0x1D0`..`+0x1D3`: RGB, alpha, distance mode and spot enable.
    pub const COLOUR_ATTENUATION_FLAGS: usize = 0x1d0;
    pub const COLOUR_SPEED: usize = 0x1d8;
    pub const COLOUR_SPEED_RANGE: usize = 0x1e8;
    pub const COLOUR_ACCEL: usize = 0x1f8;
    pub const EMITTER_LIFE: usize = 0x208;
    pub const ATTENUATION_DISTANCE: usize = 0x210;
    pub const ATTENUATION_INNER_ANGLE: usize = 0x214;
    pub const ATTENUATION_OUTER_ANGLE: usize = 0x218;

    /// Renderer 5 only: the size mode
    /// (0 constant, 1 with range, other bytes install nothing), the size and
    /// its range, the UV scale and the two UV offsets.
    pub const FILTER_SIZE_MODE: usize = 0x1d6;
    pub const FILTER_SIZE: usize = 0x21c;
    pub const FILTER_SIZE_RANGE: usize = 0x220;
    pub const FILTER_UV_SCALE: usize = 0x224;
    pub const FILTER_UV_OFFSET: usize = 0x228;

    pub const RECORD_BASE: usize = 0x248;
    pub const RECORD_SPAN: usize = 0x249;
    pub const RECORD_STEP: usize = 0x24a;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Volume {
    Point,

    Box,

    Sphere { rotation_based: bool },

    SphereSurface { rotation_based: bool },

    Spot,

    Cylinder { rotation_based: bool },

    CylinderSurface { rotation_based: bool },

    Mesh,
}

impl Volume {
    pub fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Point,
            1 => Self::Box,
            2 => Self::Sphere {
                rotation_based: false,
            },
            3 => Self::SphereSurface {
                rotation_based: false,
            },
            4 => Self::Spot,
            5 => Self::Sphere {
                rotation_based: true,
            },
            6 => Self::SphereSurface {
                rotation_based: true,
            },
            7 => Self::Cylinder {
                rotation_based: false,
            },
            8 => Self::CylinderSurface {
                rotation_based: false,
            },
            9 => Self::Cylinder {
                rotation_based: true,
            },
            10 => Self::CylinderSurface {
                rotation_based: true,
            },
            11 => Self::Mesh,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Box => "box",
            Self::Sphere { .. } => "sphere",
            Self::SphereSurface { .. } => "sphere-surface",
            Self::Spot => "spot",
            Self::Cylinder { .. } => "cylinder",
            Self::CylinderSurface { .. } => "cylinder-surface",
            Self::Mesh => "mesh",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Launch {
    Constant,

    ConstantWithRange,

    Spot,

    AllDirection,

    PositionBased,

    Tangent,

    Normal,

    PositionBasedXz,
}

impl Launch {
    pub fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Constant,
            1 => Self::ConstantWithRange,
            2 => Self::Spot,
            3 => Self::AllDirection,
            4 => Self::PositionBased,
            5 => Self::Tangent,
            6 => Self::Normal,
            7 => Self::PositionBasedXz,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::ConstantWithRange => "constant-with-range",
            Self::Spot => "spot",
            Self::AllDirection => "all-direction",
            Self::PositionBased => "position-based",
            Self::Tangent => "tangent",
            Self::Normal => "normal",
            Self::PositionBasedXz => "position-based-xz",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Acceleration {
    Constant,

    ConstantWithRange,

    Increase,
}

impl Acceleration {
    pub fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Constant,
            1 => Self::ConstantWithRange,
            2 => Self::Increase,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::ConstantWithRange => "constant-with-range",
            Self::Increase => "increase",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ColourMode {
    Constant,
    ConstantWithRange,
    PositionBased,
}

impl ColourMode {
    pub fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Constant,
            1 => Self::ConstantWithRange,
            2 => Self::PositionBased,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ColourAcceleration {
    Constant,
    RelativeToInitialSpeed,
    /// Other bytes set nothing, retaining zero.
    ConstructorDefault,
}

impl ColourAcceleration {
    pub fn from_byte(value: u8) -> Self {
        match value {
            0 => Self::Constant,
            1 => Self::RelativeToInitialSpeed,
            _ => Self::ConstructorDefault,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RangeMode {
    Constant,
    WithRange,
    XyConnected,
}

impl RangeMode {
    pub fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Constant,
            1 => Self::WithRange,
            2 => Self::XyConnected,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Life {
    /// Runtime 0: the compare chain has no arm, so the particle never dies.
    Never,

    Age,

    Distance,

    Alpha,

    TextureLoop,

    Plane,

    Callback,
}

impl Life {
    /// The particle record's `+0x68` byte to the runtime mode.
    pub fn from_authored(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Age,
            1 => Self::Distance,
            2 => Self::Alpha,
            3 => Self::TextureLoop,
            4 => Self::Plane,
            5 => Self::Callback,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Age => "age",
            Self::Distance => "distance",
            Self::Alpha => "alpha",
            Self::TextureLoop => "texture-loop",
            Self::Plane => "plane",
            Self::Callback => "callback",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Renderer {
    /// 0 — dots (VU1 program 3), `PRIM` POINT.
    Dot,
    /// 1 — lines (VU1 program 4), `PRIM` LINE + IIP.
    Line,
    /// 2 — broad lines (VU1 program 5), TRISTRIP + IIP.
    BroadLine,
    /// 3 — sprites (VU1 program 6), TRISTRIP|TME|ABE: the camera-facing quad
    /// `R(theta)·diag(Sx, Sy)` builds.
    Sprite,
    /// 4 — sprite lines (VU1 program 7), TRISTRIP|IIP|TME|ABE: a **stretched**
    /// quad through the element's own stream vertices, each offset
    /// perpendicular to the segment.
    SpriteLine,

    FilterSprite,
    /// 6 — 3D sprites (VU1 program 9), the same GIF tag as
    /// [`Renderer::Sprite`].
    Sprite3D,
}

impl Renderer {
    #[must_use]
    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            0 => Self::Dot,
            1 => Self::Line,
            2 => Self::BroadLine,
            3 => Self::Sprite,
            4 => Self::SpriteLine,
            5 => Self::FilterSprite,
            6 => Self::Sprite3D,
            _ => return None,
        })
    }

    #[must_use]
    pub fn vu1_program(self) -> u8 {
        self as u8 + 3
    }

    #[must_use]
    pub fn microprogram(self) -> &'static str {
        match self {
            Self::Dot => "vu1_dotparticle_renderer",
            Self::Line => "vu1_lineparticle_renderer",
            Self::BroadLine => "vu1_broadlineparticle_renderer",
            Self::Sprite => "vu1_spriteparticle_renderer",
            Self::SpriteLine => "vu1_spritelineparticle_renderer",
            Self::FilterSprite => "vu1_filterspriteparticle_renderer",
            Self::Sprite3D => "vu1_3dspriteparticle_renderer",
        }
    }

    /// Whether this mode expands an element into a quad stretched through its
    /// stream vertices rather than a camera-facing disc.
    #[must_use]
    pub fn is_stretched(self) -> bool {
        matches!(self, Self::Line | Self::BroadLine | Self::SpriteLine)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Inherit {
    pub node: Option<i32>,
    /// The count each emission into the bound node hands over.
    pub count: u8,
    /// The inherit flags.
    pub flags: u8,
}

impl Inherit {
    pub const POSITION: u8 = 1;

    pub const VELOCITY: u8 = 2;

    pub const ACCELERATION: u8 = 4;

    pub const COLOUR: u8 = 8;
}

/// Birth attenuation installed when the particles are created.
/// Source flags are kept even when the channel gate skips both setters.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ColourAttenuation {
    /// Authored RGB enable, alpha enable, distance mode and spot enable.
    pub source_flags: [u8; 4],
    /// Used as distance or squared distance by mode 0/1.
    pub distance: f32,
    /// The full authored cone angles.
    pub angles: [f32; 2],
    /// Square of the fast cosine of half the outer angle.
    pub outer_cos_squared: f32,
    /// Reciprocal difference of the squared half-angle cosines.
    pub inverse_cos_squared_span: f32,
}

impl ColourAttenuation {
    #[must_use]
    pub fn enabled(self) -> bool {
        self.source_flags[0] != 0 || self.source_flags[1] != 0
    }

    #[must_use]
    pub fn spot_enabled(self) -> bool {
        self.enabled() && self.source_flags[3] != 0
    }
}

/// An armed engine takes its clip-out clock from the authored grace; an
/// unarmed one keeps zero. The facing fields come from the FSS node, not the
/// particle record: [`decode`] leaves them clear and the tree loader fills
/// them.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClipOut {
    /// [`offsets::CLIP_OUT_FREEZE`] != 0.
    pub freeze: bool,
    /// [`offsets::CLIP_OUT_GRACE`], as authored.
    pub grace: f32,
    /// The engine's object flags as the tree build derives them from the
    /// node's `+0x1C` (`ssf::Node::object_flags`): bit 0 → 0x2 (the facing
    /// gate), 0x800 → 0x800 (its fade), 0x1000 → 0x1000, 0x8000 → 0x4000
    /// (test the parent's matrix).
    pub object_flags: u16,
    /// The parent node's world matrix (in the engine's column layout) at the
    /// tree build, linked only for a following engine. Kept only when the
    /// facing gate reads it (`object_flags` 0x2 and 0x4000).
    pub parent_world: Option<super::Matrix>,
    /// The engine's own visibility gate (0x20): the FSS node's `+0x1C` bit 3.
    pub engine_gated: bool,
    /// The engine's inherit-visibility bit (0x200): the node's `+0x14` bit 9.
    pub engine_inherits: bool,
    /// The tree parent whose inherited visibility the engine multiplies, in
    /// the concatenated FSS order; linked only for a following engine.
    pub engine_parent: Option<usize>,
}

/// Renderer 5's authored terms, installed only for that renderer.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FilterSprite {
    /// [`offsets::FILTER_SIZE_MODE`]: 0 sets a constant size (emitter size
    /// mode 1), 1 a ranged one (mode 2); any other byte sets neither and the
    /// size mode stays 0.
    pub size_mode: u8,
    /// [`offsets::FILTER_SIZE`] and [`offsets::FILTER_SIZE_RANGE`], which each
    /// emission writes to the element's quad lane w.
    pub size: [f32; 2],
    /// [`offsets::FILTER_UV_SCALE`], the engine's UV scale.
    pub uv_scale: f32,
    /// [`offsets::FILTER_UV_OFFSET`], the engine's UV offsets.
    pub uv_offset: [f32; 2],
}

/// Read enable flags separately because disabled coefficients can be nonzero.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EmitterMotion {
    pub offset: f32,
    pub spread: bool,
    pub velocity: f32,
}

/// One decoded particle record.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EmitterParameters {
    pub partner_node: i32,
    /// Synchronous child batch attached to each successful birth.
    #[serde(default)]
    pub linked_birth: Inherit,
    #[serde(default)]
    pub program: Vec<super::program::Command>,
    /// The pool's inherit bindings: what this emitter's own particles emit into
    /// when they die, and what they emit into on a repeating cycle while they
    /// live. See [`Inherit`].
    pub inherit: Inherit,
    pub repeat_inherit: Inherit,

    pub repeat_cycle: f32,

    pub repeat_speed_rate: f32,
    pub node: i32,
    pub pool_size: u32,

    pub connection: u8,
    /// [`offsets::RENDERER`]: see [`Renderer`].
    pub renderer: u8,

    pub width: f32,
    /// [`offsets::EXTEND_LINE`]: the stream-vertex spacing multiplier.
    pub extend_line: f32,
    /// [`offsets::TAIL_ALPHA_STEP`]: alpha lost per tail vertex.
    pub tail_alpha_step: f32,
    pub kind: u8,
    /// Record `+0x2E` != 0: this engine takes a light state and its elements
    /// are multiplied by the colour rate VU1 derives from it. See
    /// [`offsets::LIGHT_ENABLE`].
    pub light_enable: bool,
    /// Record `+0x58`, the scalar VU1's colour-rate recalculation applies to
    /// the summed light colours. See [`offsets::LIGHT_RATE`].
    pub light_rate: f32,
    pub together: bool,
    pub texture_id: i16,
    pub life: Life,
    pub life_param: f32,
    pub follow_node: bool,
    pub layer: u8,
    pub volume: Volume,
    #[serde(default)]
    pub flagged_mesh_only: bool,
    pub angle_radius_enabled: bool,
    pub orbit: [super::orbit::Parameter; 6],
    pub rate: f32,
    pub rate_percent: f32,
    pub extent: Vector,
    pub falloff: f32,
    /// [`offsets::MESH_NORMAL_PUSH`], used by volume 11.
    pub mesh_normal_push: f32,
    pub launch: Launch,
    pub launch_base: Vector,
    pub launch_range: Vector,
    /// `+0x104`/`+0x108`/`+0x10C`, the scalars modes 3/4/5/7 read.
    pub launch_scalars: [f32; 3],
    pub acceleration: Acceleration,
    pub accel_base: Vector,
    pub accel_range: Vector,
    pub accel_increase: f32,
    pub colour_mode: ColourMode,
    pub colour: Vector,
    pub colour_range: Vector,
    pub colour_attenuation: ColourAttenuation,
    pub colour_speed_mode: ColourMode,
    pub colour_speed: Vector,
    pub colour_speed_range: Vector,
    pub colour_accel_mode: ColourAcceleration,
    pub colour_accel: Vector,
    pub rotation_mode: RangeMode,
    pub rotation: [f32; 2],
    pub rotation_speed_mode: RangeMode,
    pub rotation_speed: [f32; 2],
    /// Independent first axis for a three-dimensional sprite, then its speed.
    #[serde(default)]
    pub independent_axis: [(f32, bool); 2],
    pub scale_mode: RangeMode,
    pub scale: [f32; 2],
    pub scale_speed_mode: RangeMode,
    pub scale_speed: [f32; 2],
    pub emitter_life_enabled: bool,
    pub emitter_life: [f32; 2],

    pub record: [u8; 3],
    #[serde(default)]
    pub clip_out: ClipOut,
    /// Renderer 5's terms; see [`FilterSprite`].
    #[serde(default)]
    pub filter: FilterSprite,
    #[serde(default)]
    pub motion: EmitterMotion,
    /// Linked FSS nodes resolved during tree creation. Only a pool's
    /// constructing emitter supplies the deflectors for that pool.
    #[serde(default)]
    pub deflectors: Vec<super::deflector::Deflector>,
    #[serde(default)]
    pub winds: Vec<super::wind::Wind>,
}

fn f32_at(reader: Reader<'_>, at: usize) -> io::Result<f32> {
    reader
        .u32(at)
        .map(f32::from_bits)
        .map_err(|error| invalid(error.to_string()))
}

fn vector_at(reader: Reader<'_>, at: usize) -> io::Result<Vector> {
    Ok([
        f32_at(reader, at)?,
        f32_at(reader, at + 4)?,
        f32_at(reader, at + 8)?,
        f32_at(reader, at + 12)?,
    ])
}

fn byte_at(reader: Reader<'_>, at: usize) -> io::Result<u8> {
    reader
        .bytes(at, 1)
        .map(|bytes| bytes[0])
        .map_err(|error| invalid(error.to_string()))
}

fn range_mode(
    reader: Reader<'_>,
    at: usize,
    field: &'static str,
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<Option<RangeMode>> {
    let raw = byte_at(reader, at)?;
    Ok(match RangeMode::from_byte(raw) {
        Some(mode) => Some(mode),
        None => {
            diagnostics.push(Diagnostic::UnknownRangeMode { field, value: raw });
            None
        }
    })
}

fn colour_kind(
    reader: Reader<'_>,
    at: usize,
    field: &'static str,
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<Option<ColourMode>> {
    let raw = byte_at(reader, at)?;
    Ok(match ColourMode::from_byte(raw) {
        Some(mode) => Some(mode),
        None => {
            diagnostics.push(Diagnostic::UnknownRangeMode { field, value: raw });
            None
        }
    })
}

fn inherit_at<const N: usize>(
    reader: Reader<'_>,
    node: usize,
    enable: usize,
    count: usize,
    bits: [usize; N],
) -> io::Result<Inherit> {
    if byte_at(reader, enable)? == 0 {
        return Ok(Inherit::default());
    }
    let mut flags = 0u8;
    for (index, at) in bits.into_iter().enumerate() {
        if byte_at(reader, at)? != 0 {
            flags |= 1 << index;
        }
    }
    Ok(Inherit {
        node: Some(
            reader
                .u32(node)
                .map_err(|error| invalid(error.to_string()))? as i32,
        ),
        count: byte_at(reader, count)?,
        flags,
    })
}

/// Decode one emitter payload (`segment+0x10`).
///
/// Mode bytes outside their dispatch tables are pushed into `diagnostics` and
/// the emitter is refused, because the engine's own bounds check leaves the
/// pooled emitter's previous mode in place and that history is not kept here.
pub fn decode(
    payload: &[u8],
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<Option<EmitterParameters>> {
    if payload.len() < PAYLOAD_BYTES {
        return Err(invalid(format!(
            "SSFPARTICLE is {} bytes; the handler reads {PAYLOAD_BYTES}",
            payload.len()
        )));
    }
    let reader = Reader::new(payload);
    let version = byte_at(reader, offsets::VERSION)?;
    if version != VERSION {
        diagnostics.push(Diagnostic::UnsupportedEmitterVersion { version });
        return Ok(None);
    }
    let range_byte = byte_at(reader, offsets::RANGE_MODE)?;
    let Some(volume) = Volume::from_byte(range_byte) else {
        diagnostics.push(Diagnostic::UnknownVolume { value: range_byte });
        return Ok(None);
    };
    let kind = byte_at(reader, offsets::KIND)?;
    let renderer = byte_at(reader, offsets::RENDERER)?;
    let launch_byte = if kind == 0 {
        0
    } else {
        byte_at(reader, offsets::LAUNCH_MODE)?
    };
    let Some(launch) = Launch::from_byte(launch_byte) else {
        diagnostics.push(Diagnostic::UnknownLaunch { value: launch_byte });
        return Ok(None);
    };
    let accel_byte = if kind == 0 {
        0
    } else {
        byte_at(reader, offsets::ACCEL_MODE)?
    };
    let Some(acceleration) = Acceleration::from_byte(accel_byte) else {
        diagnostics.push(Diagnostic::UnknownAcceleration { value: accel_byte });
        return Ok(None);
    };
    let life_byte = byte_at(reader, offsets::LIFE_MODE)?;
    let Some(life) = Life::from_authored(life_byte) else {
        diagnostics.push(Diagnostic::UnknownLife { value: life_byte });
        return Ok(None);
    };
    // The texture record is independent of the four transform setters.
    // Only the scale pairs accept the connected-axes selector.
    let texture_setters = matches!(renderer, 3 | 5 | 6);
    let mut installed = |at, field, scalar: bool| -> io::Result<Option<RangeMode>> {
        if !texture_setters || (scalar && byte_at(reader, at)? == 2) {
            return Ok(Some(RangeMode::Constant));
        }
        range_mode(reader, at, field, diagnostics)
    };
    let (Some(rotation_mode), Some(rotation_speed_mode), Some(scale_mode), Some(scale_speed_mode)) = (
        installed(offsets::ROTATION_MODE, "rotation", true)?,
        installed(offsets::ROTATION_SPEED_MODE, "rotation-speed", true)?,
        installed(offsets::SCALE_MODE, "scale", false)?,
        installed(offsets::SCALE_SPEED_MODE, "scale-speed", false)?,
    ) else {
        return Ok(None);
    };
    let (Some(colour_kind), Some(colour_speed_kind)) = (
        colour_kind(reader, offsets::COLOUR_MODE, "colour", diagnostics)?,
        if kind < 2 {
            Some(ColourMode::Constant)
        } else {
            colour_kind(
                reader,
                offsets::COLOUR_SPEED_MODE,
                "colour-speed",
                diagnostics,
            )?
        },
    ) else {
        return Ok(None);
    };

    let authored_life_param = f32_at(reader, offsets::LIFE_PARAM)?;
    let life_param = if life == Life::Distance {
        authored_life_param * authored_life_param
    } else {
        authored_life_param
    };
    let inherit = inherit_at(
        reader,
        offsets::INHERIT_NODE,
        offsets::INHERIT_ENABLE,
        offsets::INHERIT_COUNT,
        offsets::INHERIT_FLAG_BITS,
    )?;
    let repeat_inherit = inherit_at(
        reader,
        offsets::REPEAT_NODE,
        offsets::REPEAT_ENABLE,
        offsets::REPEAT_COUNT,
        offsets::REPEAT_FLAG_BITS,
    )?;
    let angle_radius_enabled = kind >= 3 && byte_at(reader, offsets::ANGLE_RADIUS_ENABLE)? != 0;
    let mut colour_attenuation = ColourAttenuation {
        source_flags: std::array::from_fn(|lane| payload[offsets::COLOUR_ATTENUATION_FLAGS + lane]),
        distance: f32_at(reader, offsets::ATTENUATION_DISTANCE)?,
        angles: [
            f32_at(reader, offsets::ATTENUATION_INNER_ANGLE)?,
            f32_at(reader, offsets::ATTENUATION_OUTER_ANGLE)?,
        ],
        ..ColourAttenuation::default()
    };
    if colour_attenuation.enabled() {
        // Emission has only modes 0/1; other bytes leave the attenuation
        // unwritten. Refuse an enabled unknown mode rather than invent it.
        if colour_attenuation.source_flags[2] > 1 {
            diagnostics.push(Diagnostic::UnknownRangeMode {
                field: "colour-attenuation",
                value: colour_attenuation.source_flags[2],
            });
            return Ok(None);
        }
        if colour_attenuation.spot_enabled() {
            // The fast cosine of each half angle, then scalar mul/sub/div in
            // this order.
            use crate::camera_runtime::r5900::{div, mul, sub};
            let inner = super::math::fast_sincos(mul(0.5, colour_attenuation.angles[0]))[0];
            let outer = super::math::fast_sincos(mul(0.5, colour_attenuation.angles[1]))[0];
            let inner_squared = mul(inner, inner);
            let outer_squared = mul(outer, outer);
            colour_attenuation.outer_cos_squared = outer_squared;
            colour_attenuation.inverse_cos_squared_span =
                div(1.0, sub(inner_squared, outer_squared));
        }
    }
    let mut orbit = [super::orbit::Parameter::default(); 6];
    if angle_radius_enabled {
        // The six orbit parameters' mode, base and range offsets.
        for (index, (mode, base, range)) in [
            (0x77, 0xbc, 0xc4),
            (0xe8, 0xcc, 0xd8),
            (0xea, 0x110, 0x118),
            (0xeb, 0x120, 0x12c),
            (0x141, 0x160, 0x168),
            (0x142, 0x170, 0x17c),
        ]
        .into_iter()
        .enumerate()
        {
            let raw = byte_at(reader, mode)?;
            if raw > 1 {
                diagnostics.push(Diagnostic::UnknownRangeMode {
                    field: "angle-radius",
                    value: raw,
                });
                return Ok(None);
            }
            orbit[index].ranged = raw == 1;
            for lane in 0..super::orbit::LANES[index] {
                orbit[index].base[lane] = f32_at(reader, base + lane * 4)?;
                orbit[index].range[lane] = f32_at(reader, range + lane * 4)?;
            }
        }
    }
    let enabled_scale = |flag, scale| {
        if byte_at(reader, flag)? != 0 {
            f32_at(reader, scale)
        } else {
            Ok(0.0)
        }
    };
    let mut independent_axis = [(0., false); 2];
    if renderer == 6 {
        for (i, axis) in independent_axis.iter_mut().enumerate() {
            // The ranged setter writes both operands into the same base
            // lane. Its delay slot replaces the base, leaving spread zero.
            match byte_at(reader, 0x24b + i)? {
                0 => *axis = (f32_at(reader, 0x230 + 8 * i)?, false),
                1 => *axis = (f32_at(reader, 0x234 + 8 * i)?, true),
                _ => {}
            }
        }
    }
    Ok(Some(EmitterParameters {
        program: if kind == 5 && payload[offsets::TOGETHER] == 0 {
            super::program::decode(payload)?
        } else {
            Vec::new()
        },
        independent_axis,
        linked_birth: inherit_at(
            reader,
            offsets::LINK_NODE,
            offsets::LINK_ENABLE,
            offsets::LINK_COUNT,
            [0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f, 0x80],
        )?,
        deflectors: Vec::new(),
        winds: Vec::new(),
        motion: EmitterMotion {
            offset: enabled_scale(offsets::MOTION_OFFSET_ENABLE, offsets::MOTION_OFFSET)?,
            spread: byte_at(reader, offsets::SPREAD_BIRTHS)? != 0,
            velocity: enabled_scale(offsets::VELOCITY_INHERIT_ENABLE, offsets::VELOCITY_INHERIT)?,
        },
        partner_node: reader
            .u32(offsets::PARTNER_NODE)
            .map_err(|error| invalid(error.to_string()))? as i32,
        inherit,
        repeat_inherit,
        repeat_cycle: f32_at(reader, offsets::REPEAT_CYCLE)?,
        repeat_speed_rate: f32_at(reader, offsets::REPEAT_SPEED_RATE)?,
        node: reader
            .u32(offsets::NODE)
            .map_err(|error| invalid(error.to_string()))? as i32,
        pool_size: reader
            .u32(offsets::POOL_SIZE)
            .map_err(|error| invalid(error.to_string()))?,
        connection: byte_at(reader, offsets::CONNECTION)?,
        renderer,
        width: f32_at(reader, offsets::WIDTH)?,
        extend_line: f32_at(reader, offsets::EXTEND_LINE)?,
        tail_alpha_step: f32_at(reader, offsets::TAIL_ALPHA_STEP)?,
        kind,
        light_enable: byte_at(reader, offsets::LIGHT_ENABLE)? != 0,
        light_rate: f32_at(reader, offsets::LIGHT_RATE)?,
        together: byte_at(reader, offsets::TOGETHER)? != 0,
        texture_id: reader
            .u16(offsets::TEXTURE_ID)
            .map_err(|error| invalid(error.to_string()))? as i16,
        life,
        life_param,
        follow_node: byte_at(reader, offsets::FOLLOW_NODE)? != 0,
        layer: byte_at(reader, offsets::LAYER)?,
        volume,
        flagged_mesh_only: payload[0x1d4] != 0,
        angle_radius_enabled,
        orbit,
        rate: f32_at(reader, offsets::RATE)?,
        rate_percent: f32_at(reader, offsets::RATE_PERCENT)?,
        extent: [
            f32_at(reader, offsets::EXTENT)?,
            f32_at(reader, offsets::EXTENT + 4)?,
            f32_at(reader, offsets::EXTENT + 8)?,
            0.0,
        ],
        falloff: f32_at(reader, offsets::FALLOFF)?,
        mesh_normal_push: f32_at(reader, offsets::MESH_NORMAL_PUSH)?,
        launch,
        launch_base: vector_at(reader, offsets::LAUNCH_BASE)?,
        launch_range: vector_at(reader, offsets::LAUNCH_RANGE)?,
        launch_scalars: [
            f32_at(reader, offsets::LAUNCH_SCALARS)?,
            f32_at(reader, offsets::LAUNCH_SCALARS + 4)?,
            f32_at(reader, offsets::LAUNCH_SCALARS + 8)?,
        ],
        acceleration,
        accel_base: vector_at(reader, offsets::ACCEL_BASE)?,
        accel_range: vector_at(reader, offsets::ACCEL_RANGE)?,
        accel_increase: f32_at(reader, offsets::ACCEL_INCREASE)?,
        colour_mode: colour_kind,
        colour: vector_at(reader, offsets::COLOUR)?,
        colour_range: vector_at(reader, offsets::COLOUR_RANGE)?,
        colour_attenuation,
        colour_speed_mode: colour_speed_kind,
        colour_speed: vector_at(reader, offsets::COLOUR_SPEED)?,
        colour_speed_range: vector_at(reader, offsets::COLOUR_SPEED_RANGE)?,
        colour_accel_mode: ColourAcceleration::from_byte(byte_at(
            reader,
            offsets::COLOUR_ACCEL_MODE,
        )?),
        colour_accel: vector_at(reader, offsets::COLOUR_ACCEL)?,
        rotation_mode,
        rotation: if !texture_setters || byte_at(reader, offsets::ROTATION_MODE)? > 1 {
            [0., 0.]
        } else {
            [
                f32_at(reader, offsets::ROTATION)?,
                f32_at(reader, offsets::ROTATION_RANGE)?,
            ]
        },
        rotation_speed_mode,
        rotation_speed: if !texture_setters || byte_at(reader, offsets::ROTATION_SPEED_MODE)? > 1 {
            [0., 0.]
        } else {
            [
                f32_at(reader, offsets::ROTATION_SPEED)?,
                f32_at(reader, offsets::ROTATION_SPEED_RANGE)?,
            ]
        },
        scale_mode,
        scale: if !texture_setters {
            [1., 0.]
        } else {
            [
                f32_at(reader, offsets::SCALE)?,
                f32_at(reader, offsets::SCALE_RANGE)?,
            ]
        },
        scale_speed_mode,
        scale_speed: if !texture_setters {
            [0., 0.]
        } else {
            [
                f32_at(reader, offsets::SCALE_SPEED)?,
                f32_at(reader, offsets::SCALE_SPEED_RANGE)?,
            ]
        },
        emitter_life_enabled: byte_at(reader, offsets::EMITTER_LIFE_ENABLE)? != 0,
        emitter_life: [
            f32_at(reader, offsets::EMITTER_LIFE)?,
            f32_at(reader, offsets::EMITTER_LIFE + 4)?,
        ],
        record: [
            byte_at(reader, offsets::RECORD_BASE)?,
            byte_at(reader, offsets::RECORD_SPAN)?,
            byte_at(reader, offsets::RECORD_STEP)?,
        ],
        clip_out: ClipOut {
            freeze: byte_at(reader, offsets::CLIP_OUT_FREEZE)? != 0,
            grace: f32_at(reader, offsets::CLIP_OUT_GRACE)?,
            ..ClipOut::default()
        },
        filter: FilterSprite {
            size_mode: byte_at(reader, offsets::FILTER_SIZE_MODE)?,
            size: [
                f32_at(reader, offsets::FILTER_SIZE)?,
                f32_at(reader, offsets::FILTER_SIZE_RANGE)?,
            ],
            uv_scale: f32_at(reader, offsets::FILTER_UV_SCALE)?,
            uv_offset: [
                f32_at(reader, offsets::FILTER_UV_OFFSET)?,
                f32_at(reader, offsets::FILTER_UV_OFFSET + 4)?,
            ],
        },
    }))
}
