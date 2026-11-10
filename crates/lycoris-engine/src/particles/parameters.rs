use super::{Diagnostic, Vector};
use lycoris_formats::reader::Reader;
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub const PAYLOAD_BYTES: usize = 0x250;

pub const VERSION: u8 = 6;

/// Field offsets inside `SSFPARTICLE`.
pub mod offsets {

    pub const INHERIT_NODE: usize = 0x00;

    pub const PARTNER_NODE: usize = 0x04;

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
    /// `+0x6D`: arms the engine's clip-out freeze (`engine+0xAEB`).
    pub const CLIP_OUT_FREEZE: usize = 0x6d;
    /// `+0x6E`: paint bucket for the engine's draw.
    pub const LAYER: usize = 0x6e;

    pub const INHERIT_ENABLE: usize = 0x6f;

    pub const INHERIT_COUNT: usize = 0x70;

    pub const INHERIT_FLAG_BITS: [usize; 4] = [0x71, 0x72, 0x73, 0x74];

    pub const REPEAT_ENABLE: usize = 0x81;

    pub const REPEAT_COUNT: usize = 0x82;

    pub const REPEAT_FLAG_BITS: [usize; 4] = [0x83, 0x84, 0x85, 0x86];

    pub const REPEAT_CYCLE: usize = 0x90;

    pub const REPEAT_SPEED_RATE: usize = 0x94;

    pub const RANGE_MODE: usize = 0x75;

    pub const ANGLE_RADIUS_ENABLE: usize = 0x76;

    pub const LIFE_PARAM: usize = 0x98;
    /// `+0xA0`: seconds an armed engine runs while culled (`engine+0xABC`).
    pub const CLIP_OUT_GRACE: usize = 0xa0;

    pub const RATE: usize = 0xa4;

    pub const RATE_PERCENT: usize = 0xa8;
    /// `+0xAC`..`+0xB4`: emission extent -> `emitter+0x220`.
    pub const EXTENT: usize = 0xac;
    /// `+0xB8`: shaping constant -> `emitter+0x3F8`.
    pub const FALLOFF: usize = 0xb8;

    pub const MESH_NORMAL_PUSH: usize = 0xe4;

    pub const LAUNCH_MODE: usize = 0xe9;
    /// `+0xEC`/`+0xF8`: launch base and range -> `emitter+0x230`/`+0x240`.
    pub const LAUNCH_BASE: usize = 0xec;
    pub const LAUNCH_RANGE: usize = 0xf8;
    /// `+0x104`..`+0x10C`: the scalar launch arguments modes 3/4/5/7 take.
    pub const LAUNCH_SCALARS: usize = 0x104;

    pub const ACCEL_MODE: usize = 0x140;
    pub const ACCEL_BASE: usize = 0x144;
    pub const ACCEL_RANGE: usize = 0x150;

    pub const ACCEL_INCREASE: usize = 0x15c;
    /// `+0x143`: colour mode -> `emitter+0x483`.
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

    /// Renderer 5 only (CreateParticles USA 235B48..235BC4): the size mode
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
    /// CreateParticles calls no setter for other bytes, retaining zero.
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
    /// `SSFPARTICLE+0x68` to the runtime mode.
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
    /// 0 — `vu1_dotparticle_renderer` (program 3), `PRIM` POINT.
    Dot,
    /// 1 — `vu1_lineparticle_renderer` (program 4), `PRIM` LINE + IIP.
    Line,
    /// 2 — `vu1_broadlineparticle_renderer` (program 5), TRISTRIP + IIP.
    BroadLine,
    /// 3 — `vu1_spriteparticle_renderer` (program 6), TRISTRIP|TME|ABE: the
    /// camera-facing quad `R(theta)·diag(Sx, Sy)` builds.
    Sprite,
    /// 4 — `vu1_spritelineparticle_renderer` (program 7), TRISTRIP|IIP|TME|ABE:
    /// a **stretched** quad through the element's own stream vertices, each
    /// offset perpendicular to the segment.
    SpriteLine,

    FilterSprite,
    /// 6 — `vu1_3dspriteparticle_renderer` (program 9), the same GIF tag as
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
    /// `SetEmitNumber` / `SetRepeatEmitNumber`, the count handed to `Emit`.
    pub count: u8,
    /// `SetInheritFlag` / `SetRepeatInheritFlag`.
    pub flags: u8,
}

impl Inherit {
    pub const POSITION: u8 = 1;

    pub const VELOCITY: u8 = 2;

    pub const ACCELERATION: u8 = 4;

    pub const COLOUR: u8 = 8;
}

/// Birth attenuation installed by USA CreateParticles234AE8..234B70.
/// Source flags are retained even when the channel gate skips both setters.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ColourAttenuation {
    /// Authored RGB enable, alpha enable, distance mode and spot enable.
    pub source_flags: [u8; 4],
    /// Runtime `+0x40C`, used as distance or squared distance by mode 0/1.
    pub distance: f32,
    /// The full authored cone angles (`+0x410`/`+0x414`).
    pub angles: [f32; 2],
    /// `+0x418`: square of native fast cosine of half the outer angle.
    pub outer_cos_squared: f32,
    /// `+0x41C`: reciprocal difference of the squared half-angle cosines.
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

/// CreateParticles 2348DC..2348F4: an armed engine (`+0xAEB`) takes its
/// `+0xABC` clock from `+0xA0`; an unarmed one keeps the constructor's zero.
/// The facing fields come from the FSS node, not the `SSFPARTICLE`: [`decode`]
/// leaves them clear and the tree loader fills them.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClipOut {
    /// [`offsets::CLIP_OUT_FREEZE`] != 0.
    pub freeze: bool,
    /// [`offsets::CLIP_OUT_GRACE`], as authored.
    pub grace: f32,
    /// The engine's `+0x6C` as CreateTree stores it (23C250..23C2C4) from
    /// the node's `+0x1C` (`ssf::Node::object_flags`): bit 0 → 0x2 (the
    /// facing gate), 0x800 → 0x800 (its fade), 0x1000 → 0x1000, 0x8000 →
    /// 0x4000 (test the `+0x208` parent's matrix).
    pub object_flags: u16,
    /// `+0x208`'s GetMatrix (`+0x90`, in the engine's column layout) at
    /// CreateTree: the parent node's object, which 23C324..23C350 links only
    /// for a following engine (emitter `+0x499` bit 1). Kept only when the
    /// facing gate reads it (`object_flags` 0x2 and 0x4000).
    pub parent_world: Option<super::Matrix>,
}

/// Renderer 5's authored terms, which `CSsfHandler::CreateParticles` installs
/// only for that renderer (USA 235B48..235BC4).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FilterSprite {
    /// [`offsets::FILTER_SIZE_MODE`]: 0 calls the constant setter (USA 1FE6E0,
    /// emitter `+0x490 = 1`), 1 the ranged one (1FE6C0, `+0x490 = 2`); any
    /// other byte calls neither and the constructor's `+0x490 = 0` (1FF8A0)
    /// stays.
    pub size_mode: u8,
    /// [`offsets::FILTER_SIZE`] and [`offsets::FILTER_SIZE_RANGE`]: emitter
    /// `+0x43C`/`+0x440`, which `Emit` writes to the element's quad lane w
    /// (USA 1FD990..1FDA60).
    pub size: [f32; 2],
    /// [`offsets::FILTER_UV_SCALE`]: engine `+0xA70` and `+0xA74`.
    pub uv_scale: f32,
    /// [`offsets::FILTER_UV_OFFSET`]: engine `+0xA78`/`+0xA7C`.
    pub uv_offset: [f32; 2],
}

/// One decoded `SSFPARTICLE`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EmitterParameters {
    pub partner_node: i32,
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
    /// `SSFPARTICLE+0x2E` != 0: this engine takes a LIGHTSTATE and its elements
    /// are multiplied by the colour rate VU1 derives from it. See
    /// [`offsets::LIGHT_ENABLE`].
    pub light_enable: bool,
    /// `SSFPARTICLE+0x58`, the scalar `_$Vu1RecalcColorRate` applies to the
    /// summed light colours. See [`offsets::LIGHT_RATE`].
    pub light_rate: f32,
    pub together: bool,
    pub texture_id: i16,
    pub life: Life,
    pub life_param: f32,
    pub follow_node: bool,
    pub layer: u8,
    pub volume: Volume,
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

fn inherit_at(
    reader: Reader<'_>,
    node: usize,
    enable: usize,
    count: usize,
    bits: [usize; 4],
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
/// pooled emitter's previous mode in place and this port has no such history.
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
    let launch_byte = byte_at(reader, offsets::LAUNCH_MODE)?;
    let Some(launch) = Launch::from_byte(launch_byte) else {
        diagnostics.push(Diagnostic::UnknownLaunch { value: launch_byte });
        return Ok(None);
    };
    let accel_byte = byte_at(reader, offsets::ACCEL_MODE)?;
    let Some(acceleration) = Acceleration::from_byte(accel_byte) else {
        diagnostics.push(Diagnostic::UnknownAcceleration { value: accel_byte });
        return Ok(None);
    };
    let life_byte = byte_at(reader, offsets::LIFE_MODE)?;
    let Some(life) = Life::from_authored(life_byte) else {
        diagnostics.push(Diagnostic::UnknownLife { value: life_byte });
        return Ok(None);
    };
    let (Some(rotation_mode), Some(rotation_speed_mode), Some(scale_mode), Some(scale_speed_mode)) = (
        range_mode(reader, offsets::ROTATION_MODE, "rotation", diagnostics)?,
        range_mode(
            reader,
            offsets::ROTATION_SPEED_MODE,
            "rotation-speed",
            diagnostics,
        )?,
        range_mode(reader, offsets::SCALE_MODE, "scale", diagnostics)?,
        range_mode(
            reader,
            offsets::SCALE_SPEED_MODE,
            "scale-speed",
            diagnostics,
        )?,
    ) else {
        return Ok(None);
    };

    let (Some(colour_kind), Some(colour_speed_kind)) = (
        colour_kind(reader, offsets::COLOUR_MODE, "colour", diagnostics)?,
        colour_kind(
            reader,
            offsets::COLOUR_SPEED_MODE,
            "colour-speed",
            diagnostics,
        )?,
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
    let kind = byte_at(reader, offsets::KIND)?;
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
        // Emit1FB250..1FB300 has only modes 0/1; other bytes leave f20
        // unwritten. Refuse an enabled unknown mode rather than invent it.
        if colour_attenuation.source_flags[2] > 1 {
            diagnostics.push(Diagnostic::UnknownRangeMode {
                field: "colour-attenuation",
                value: colour_attenuation.source_flags[2],
            });
            return Ok(None);
        }
        if colour_attenuation.spot_enabled() {
            // EnableSpotAttenuation1F8BB4..1F8BF4 calls native fast_cosf
            // with each half angle, then scalar mul/sub/div in this order.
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
        // CSsfHandler::CreateParticles USA2347A8..234FB8.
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
    Ok(Some(EmitterParameters {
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
        renderer: byte_at(reader, offsets::RENDERER)?,
        width: f32_at(reader, offsets::WIDTH)?,
        extend_line: f32_at(reader, offsets::EXTEND_LINE)?,
        tail_alpha_step: f32_at(reader, offsets::TAIL_ALPHA_STEP)?,
        kind: byte_at(reader, offsets::KIND)?,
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
        rotation: [
            f32_at(reader, offsets::ROTATION)?,
            f32_at(reader, offsets::ROTATION_RANGE)?,
        ],
        rotation_speed_mode,
        rotation_speed: [
            f32_at(reader, offsets::ROTATION_SPEED)?,
            f32_at(reader, offsets::ROTATION_SPEED_RANGE)?,
        ],
        scale_mode,
        scale: [
            f32_at(reader, offsets::SCALE)?,
            f32_at(reader, offsets::SCALE_RANGE)?,
        ],
        scale_speed_mode,
        scale_speed: [
            f32_at(reader, offsets::SCALE_SPEED)?,
            f32_at(reader, offsets::SCALE_SPEED_RANGE)?,
        ],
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
