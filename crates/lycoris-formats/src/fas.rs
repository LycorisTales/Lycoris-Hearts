use crate::{chain::Segment, reader::Reader};
use std::{borrow::Cow, io};

mod owned;
pub use owned::OwnedAnimation;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub const HFAS_VERSION: u32 = 9;

pub const CONTROLLER_CLASS: &[u8; 0x151] =
    b"VvVQqQSVvVfFfFfFFfFFfFFfFLLAfFFfFFfFfvvVfFffFffFffFvvVfFffFffFff\
FffFvvVfFffFffFVfFVf-fFfFfFfFfFvVfFfFfFfFfFvVvVvVvVfFfFfFfFfFfFf\
FvVvVfFvVvVfFfFfFfFfFvVvVvVfFvVfFfFfFfFfFfFfFfFfFvVfFvVfFvVfFfFf\
FfFfFfFfFfFfFvVvVvVvVvVfFvVvVfFfFvVfFvVfFvVvVfFfFvVfFfFfFffFffFf\
fFffFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFfFvVvVCfFfFfFfFfF\
fFfFfFfFfFfFvVvVc";

pub const COMP_ROT_SCALE: f32 = f32::from_bits(0x3800_0000);

pub const LOW_COMP_ROT_SCALE: f32 = f32::from_bits(0x3400_0001);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ControllerClass {
    VectorLinear,
    VectorHermite,
    QuaternionLinear,
    QuaternionHermite,
    Squad,
    FloatLinear,
    FloatHermite,
    Link,
    LookAt,
    CompRot,
    LowCompRot,

    NoController,
}
impl ControllerClass {
    pub fn from_letter(letter: u8) -> Option<Self> {
        Some(match letter {
            b'v' => Self::VectorLinear,
            b'V' => Self::VectorHermite,
            b'q' => Self::QuaternionLinear,
            b'Q' => Self::QuaternionHermite,
            b'S' => Self::Squad,
            b'f' => Self::FloatLinear,
            b'F' => Self::FloatHermite,
            b'L' => Self::Link,
            b'A' => Self::LookAt,
            b'C' => Self::CompRot,
            b'c' => Self::LowCompRot,
            b'-' => Self::NoController,
            _ => return None,
        })
    }

    pub fn for_type(type_id: i16) -> Option<Self> {
        let index = usize::try_from(type_id).ok()?;
        Self::from_letter(*CONTROLLER_CLASS.get(index)?)
    }
    pub fn letter(self) -> u8 {
        match self {
            Self::VectorLinear => b'v',
            Self::VectorHermite => b'V',
            Self::QuaternionLinear => b'q',
            Self::QuaternionHermite => b'Q',
            Self::Squad => b'S',
            Self::FloatLinear => b'f',
            Self::FloatHermite => b'F',
            Self::Link => b'L',
            Self::LookAt => b'A',
            Self::CompRot => b'C',
            Self::LowCompRot => b'c',
            Self::NoController => b'-',
        }
    }

    pub fn key_stride(self) -> Option<usize> {
        Some(match self {
            Self::VectorLinear => 16,
            Self::VectorHermite => 48,
            Self::QuaternionLinear | Self::QuaternionHermite => 32,
            Self::Squad => 48,
            Self::FloatLinear => 8,
            Self::FloatHermite => 16,
            Self::CompRot => 8,
            Self::LowCompRot => 12,
            Self::Link | Self::LookAt | Self::NoController => return None,
        })
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum OutOfRange {
    /// Nibble 0.
    Clamp,
    /// Nibble 3: whole-span wrap with odd cycles reversed.
    PingPong,
    /// Nibble 4: the flagged one-shot mode that pins the last segment.
    HoldLastSegment,
    /// Other raw loop-mode nibbles. These use the compatibility looping behavior; their full
    /// runtime distinctions are not yet implemented.
    Wrap(u8),
}
impl OutOfRange {
    pub fn from_byte(raw: u8) -> Self {
        match raw & 0xf {
            0 => Self::Clamp,
            3 => Self::PingPong,
            4 => Self::HoldLastSegment,
            other => Self::Wrap(other),
        }
    }
    pub fn nibble(self) -> u8 {
        match self {
            Self::Clamp => 0,
            Self::PingPong => 3,
            Self::HoldLastSegment => 4,
            Self::Wrap(raw) => raw,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VectorKey {
    pub value: [f32; 3],
    pub time: f32,
    /// Whole authored quads. Native vector interpolation evaluates XYZW;
    /// full-quad consumers such as background ambient preserve the fourth lane.
    pub tangent_in: Option<[f32; 4]>,
    pub tangent_out: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloatKey {
    pub time: f32,
    pub value: f32,
    pub tangent_in: Option<f32>,
    pub tangent_out: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QuaternionKey {
    pub time: f32,
    pub tangent_in: f32,
    pub tangent_out: f32,
    /// `+0x0C`: no reader anywhere in the controller; preserved.
    pub unknown_0c: u32,
    pub value: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SquadKey {
    pub time: f32,
    pub tangent_in: f32,
    pub tangent_out: f32,
    pub unknown_0c: u32,
    pub value: [f32; 4],

    pub auxiliary: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompRotKey {
    pub components: [i16; 3],
    pub time: i16,
}
impl CompRotKey {
    pub fn quaternion(self) -> [f32; 4] {
        let x = f32::from(self.components[0]) * COMP_ROT_SCALE;
        let y = f32::from(self.components[1]) * COMP_ROT_SCALE;
        let z = f32::from(self.components[2]) * COMP_ROT_SCALE;
        [x, y, z, (1.0 - x * x - y * y - z * z).max(0.0).sqrt()]
    }
    pub fn time_frames(self) -> f32 {
        f32::from(self.time)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LowCompRotKey {
    pub components: [i32; 3],
    pub time: i32,
}
impl LowCompRotKey {
    pub fn quaternion(self) -> [f32; 4] {
        let x = self.components[0] as f32 * LOW_COMP_ROT_SCALE;
        let y = self.components[1] as f32 * LOW_COMP_ROT_SCALE;
        let z = self.components[2] as f32 * LOW_COMP_ROT_SCALE;
        [x, y, z, (1.0 - x * x - y * y - z * z).max(0.0).sqrt()]
    }
    pub fn time_frames(self) -> f32 {
        self.time as f32
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NamedKey<'a> {
    pub time: f32,
    /// Sixteen NUL-padded bytes, Shift-JIS in the shipped data.
    pub name: Cow<'a, [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LookAtBlock<'a> {
    pub name: Cow<'a, [u8]>,
    pub values: [i32; 2],
}

/// Decoded control points for animation sampling.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Keys<'a> {
    Vector(Vec<VectorKey>),
    Float(Vec<FloatKey>),
    Quaternion(Vec<QuaternionKey>),
    Squad(Vec<SquadKey>),
    CompRot(Vec<CompRotKey>),
    LowCompRot(Vec<LowCompRotKey>),
    /// Type ids 25 and 26 with parameter kind 1.
    Named(Vec<NamedKey<'a>>),
    /// Type id 27 with parameter kind 1.
    LookAt(LookAtBlock<'a>),
    /// The engine attaches nothing, so nothing is decoded: type id 84, a type id
    /// outside the 337-entry table, a zero or negative key count, or a
    /// name-parameter channel whose type id is not one the name path handles.
    Undecoded,
}
impl Keys<'_> {
    pub fn len(&self) -> usize {
        match self {
            Self::Vector(keys) => keys.len(),
            Self::Float(keys) => keys.len(),
            Self::Quaternion(keys) => keys.len(),
            Self::Squad(keys) => keys.len(),
            Self::CompRot(keys) => keys.len(),
            Self::LowCompRot(keys) => keys.len(),
            Self::Named(keys) => keys.len(),
            Self::LookAt(_) => 2,
            Self::Undecoded => 0,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Key frames in file order, for the classes that store a frame per key.
    pub fn times(&self) -> Vec<f32> {
        match self {
            Self::Vector(keys) => keys.iter().map(|k| k.time).collect(),
            Self::Float(keys) => keys.iter().map(|k| k.time).collect(),
            Self::Quaternion(keys) => keys.iter().map(|k| k.time).collect(),
            Self::Squad(keys) => keys.iter().map(|k| k.time).collect(),
            Self::CompRot(keys) => keys.iter().map(|k| k.time_frames()).collect(),
            Self::LowCompRot(keys) => keys.iter().map(|k| k.time_frames()).collect(),
            Self::Named(keys) => keys.iter().map(|k| k.time).collect(),
            Self::LookAt(_) => vec![0.0, 1.0],
            Self::Undecoded => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Channel<'a> {
    /// Package-relative offset of the record.
    pub offset: usize,
    /// `+0x00` and `+0x01`, raw. Only the low nibbles reach the controller.
    pub raw_out_of_range: [u8; 2],

    pub axis: u8,

    pub slot: u8,
    /// `+0x04`, signed halfword. Indexes the 337-entry controller-class table.
    pub type_id: i16,
    /// `+0x06`, signed halfword, handed to `AttachControlPoints` as the count.
    pub key_count: i16,

    pub size: u32,

    pub per_object_flag: u8,
    /// `+0x0D`. Selects how the record's body is laid out: 2 means a parameter
    /// block precedes the keys, 1 means the control points are names, anything
    /// else means the keys start immediately after the header.
    pub parameter_kind: u8,

    pub unknown_0e: [u8; 2],
    /// `None` for a type id outside the 337-entry table.
    pub class: Option<ControllerClass>,

    pub parameter: Cow<'a, [u8]>,
    pub keys: Keys<'a>,
    /// Bytes after the last control point, preserved as record padding. Channels use the leading
    /// key window; records are aligned to 16 bytes and may retain 0, 4, 8 or 12 trailing bytes.
    pub spare: Cow<'a, [u8]>,
    /// The whole record, header included.
    pub data: Cow<'a, [u8]>,
}
impl Channel<'_> {
    pub fn out_of_range_before(&self) -> OutOfRange {
        OutOfRange::from_byte(self.raw_out_of_range[0])
    }
    pub fn out_of_range_after(&self) -> OutOfRange {
        OutOfRange::from_byte(self.raw_out_of_range[1])
    }

    pub fn is_section_marker(&self) -> bool {
        self.slot == 10 && self.axis & 0xf == 0
    }
}

/// All channels driving a single named node.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track<'a> {
    /// Package-relative offset of the record.
    pub offset: usize,

    pub name: Cow<'a, [u8]>,

    pub flags: u32,
    /// `+0x14`, signed halfword. A value <= 0 means the record has no channels.
    pub channel_count: i16,
    /// `+0x16`: no reader found; preserved.
    pub unknown_16: u16,

    pub name_hash: u32,
    /// `+0x1C`: no reader found; preserved.
    pub unknown_1c: u32,
    pub channels: Vec<Channel<'a>>,
}
impl Track<'_> {
    pub fn script_only(&self) -> bool {
        self.flags & 0x10 != 0
    }
    /// The NUL-terminated part of the 16-byte name field.
    pub fn name_bytes(&self) -> &[u8] {
        let end = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.name.len());
        &self.name[..end]
    }
}

/// A decoded FAS/HFAS package.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Animation<'a> {
    /// Package-relative offset of the HFAS segment payload.
    pub header_offset: usize,

    pub track_count: u32,
    /// Payload `+0x04`, copied to `+0x38`; sizes the runtime control list.
    pub controller_count: u32,
    /// Payload `+0x08`; must be [`HFAS_VERSION`].
    pub version: u32,

    pub duration: f32,

    pub flags: [u8; 2],

    pub header_unknown: [u8; 14],
    /// Payload `+0x20`, one word per track, package-relative.
    pub track_offsets: Vec<u32>,
    pub tracks: Vec<Track<'a>>,
}
impl Animation<'_> {
    /// The last frame any channel carries a key at. Often past `duration`.
    pub fn last_key_frame(&self) -> f32 {
        self.tracks
            .iter()
            .flat_map(|track| track.channels.iter())
            .flat_map(|channel| channel.keys.times())
            .fold(0.0f32, f32::max)
    }
    pub fn channel_count(&self) -> usize {
        self.tracks.iter().map(|track| track.channels.len()).sum()
    }
}

/// Bounded allocation for untrusted packages. All four are hard caps, not hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub tracks: usize,
    /// Channels summed across the whole package.
    pub channels: usize,
    /// Control points summed across the whole package.
    pub keys: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            tracks: 16 * 1024,
            channels: 256 * 1024,
            keys: 4 * 1024 * 1024,
        }
    }
}

pub fn parameter_bytes(parameter_kind: u8, slot: u8, type_id: i16) -> usize {
    if parameter_kind == 2 {
        match type_id {
            30..=36 | 62..=64 | 76..=78 => 16,
            _ => 0,
        }
    } else if slot >= 0xf0 {
        16
    } else {
        0
    }
}

/// The `HFAS` segment of a package chain, if it has one.
pub fn find_header<'a, 'b>(segments: &'b [Segment<'a>]) -> Option<&'b Segment<'a>> {
    segments.iter().find(|segment| &segment.magic == b"HFAS")
}

/// CSafController::CreateControllers (USA 22AAF0..22ABA0): a SAF creates
/// controllers only when its chain holds an `HFAS` segment whose version word
/// is [`HFAS_VERSION`]. Otherwise it returns 0 and creates nothing; for a
/// map's slot 4 that fails the attach (CBackGround::AttachData_Main 275A94).
pub fn creates_controllers(package: &[u8], segment_limit: usize) -> io::Result<bool> {
    let segments = crate::chain::segments(package, segment_limit)?;
    Ok(find_header(&segments).is_some_and(|header| {
        Reader::new(header.payload())
            .u32(8)
            .is_ok_and(|version| version == HFAS_VERSION)
    }))
}

/// True when the chain carries an animation header. Cheap corpus predicate.
pub fn is_animation(segments: &[Segment<'_>]) -> bool {
    find_header(segments).is_some()
}

fn float_at(reader: Reader<'_>, offset: usize) -> io::Result<f32> {
    Ok(f32::from_bits(reader.u32(offset).map_err(invalid)?))
}
fn quad_at(reader: Reader<'_>, offset: usize) -> io::Result<[f32; 4]> {
    let mut values = [0.0; 4];
    for (lane, value) in values.iter_mut().enumerate() {
        let at = offset
            .checked_add(lane * 4)
            .ok_or_else(|| invalid("FAS quad offset overflow"))?;
        *value = float_at(reader, at)?;
    }
    Ok(values)
}
fn i16_at(reader: Reader<'_>, offset: usize) -> io::Result<i16> {
    Ok(reader.u16(offset).map_err(invalid)? as i16)
}

fn i24_at(bytes: &[u8], offset: usize) -> io::Result<i32> {
    let raw: [u8; 3] = Reader::new(bytes).array(offset).map_err(invalid)?;
    Ok((i32::from(raw[2] as i8) << 16) | (i32::from(raw[1]) << 8) | i32::from(raw[0]))
}

fn reserve<T>(target: &mut Vec<T>, count: usize) -> io::Result<()> {
    target.try_reserve_exact(count).map_err(io::Error::other)
}

fn decode_keys<'a>(
    class: ControllerClass,
    body: &'a [u8],
    keys: usize,
    stride: usize,
) -> io::Result<Keys<'a>> {
    let reader = Reader::new(body);
    let at = |index: usize| -> io::Result<usize> {
        index
            .checked_mul(stride)
            .ok_or_else(|| invalid("FAS key offset overflow"))
    };
    Ok(match class {
        ControllerClass::VectorLinear | ControllerClass::VectorHermite => {
            let hermite = class == ControllerClass::VectorHermite;
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = at(index)?;
                let quad = quad_at(reader, base)?;
                out.push(VectorKey {
                    value: [quad[0], quad[1], quad[2]],
                    time: quad[3],
                    tangent_in: hermite.then(|| quad_at(reader, base + 0x10)).transpose()?,
                    tangent_out: hermite.then(|| quad_at(reader, base + 0x20)).transpose()?,
                });
            }
            Keys::Vector(out)
        }
        ControllerClass::FloatLinear | ControllerClass::FloatHermite => {
            let hermite = class == ControllerClass::FloatHermite;
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = at(index)?;
                out.push(FloatKey {
                    time: float_at(reader, base)?,
                    value: float_at(reader, base + 4)?,
                    tangent_in: hermite.then(|| float_at(reader, base + 8)).transpose()?,
                    tangent_out: hermite.then(|| float_at(reader, base + 12)).transpose()?,
                });
            }
            Keys::Float(out)
        }
        ControllerClass::QuaternionLinear | ControllerClass::QuaternionHermite => {
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = at(index)?;
                out.push(QuaternionKey {
                    time: float_at(reader, base)?,
                    tangent_in: float_at(reader, base + 4)?,
                    tangent_out: float_at(reader, base + 8)?,
                    unknown_0c: reader.u32(base + 12).map_err(invalid)?,
                    value: quad_at(reader, base + 0x10)?,
                });
            }
            Keys::Quaternion(out)
        }
        ControllerClass::Squad => {
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = at(index)?;
                out.push(SquadKey {
                    time: float_at(reader, base)?,
                    tangent_in: float_at(reader, base + 4)?,
                    tangent_out: float_at(reader, base + 8)?,
                    unknown_0c: reader.u32(base + 12).map_err(invalid)?,
                    value: quad_at(reader, base + 0x10)?,
                    auxiliary: quad_at(reader, base + 0x20)?,
                });
            }
            Keys::Squad(out)
        }
        ControllerClass::CompRot => {
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = at(index)?;
                out.push(CompRotKey {
                    components: [
                        i16_at(reader, base)?,
                        i16_at(reader, base + 2)?,
                        i16_at(reader, base + 4)?,
                    ],
                    time: i16_at(reader, base + 6)?,
                });
            }
            Keys::CompRot(out)
        }
        ControllerClass::LowCompRot => {
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = at(index)?;
                out.push(LowCompRotKey {
                    components: [
                        i24_at(body, base)?,
                        i24_at(body, base + 3)?,
                        i24_at(body, base + 6)?,
                    ],
                    time: i24_at(body, base + 9)?,
                });
            }
            Keys::LowCompRot(out)
        }
        ControllerClass::Link | ControllerClass::LookAt | ControllerClass::NoController => {
            Keys::Undecoded
        }
    })
}

fn decode_named<'a>(type_id: i16, body: &'a [u8], keys: usize) -> io::Result<Keys<'a>> {
    let reader = Reader::new(body);
    match type_id {
        25 => Ok(Keys::Named(vec![NamedKey {
            time: 0.0,
            name: reader.bytes(0, 16).map_err(invalid)?.into(),
        }])),
        26 => {
            let mut out = Vec::new();
            reserve(&mut out, keys)?;
            for index in 0..keys {
                let base = index
                    .checked_mul(20)
                    .ok_or_else(|| invalid("FAS link record offset overflow"))?;
                out.push(NamedKey {
                    time: float_at(reader, base)?,
                    name: reader.bytes(base + 4, 16).map_err(invalid)?.into(),
                });
            }
            Ok(Keys::Named(out))
        }
        27 => Ok(Keys::LookAt(LookAtBlock {
            name: reader.bytes(0, 16).map_err(invalid)?.into(),
            values: [
                reader.u32(0x10).map_err(invalid)? as i32,
                reader.u32(0x14).map_err(invalid)? as i32,
            ],
        })),
        _ => Ok(Keys::Undecoded),
    }
}

fn parse_channel<'a>(
    package: &'a [u8],
    offset: usize,
    remaining_keys: &mut usize,
) -> io::Result<Channel<'a>> {
    let reader = Reader::new(package);
    let header = Reader::new(reader.bytes(offset, 0x10).map_err(invalid)?);
    let size = header.u32(8).map_err(invalid)?;
    let size_usize = usize::try_from(size).map_err(|_| invalid("FAS channel size overflow"))?;
    if size_usize < 0x10 {
        return Err(invalid("FAS channel record smaller than its header"));
    }
    let data = reader.bytes(offset, size_usize).map_err(invalid)?;
    let slot = header.bytes(3, 1).map_err(invalid)?[0];
    let type_id = i16_at(header, 4)?;
    let key_count = i16_at(header, 6)?;
    let parameter_kind = header.bytes(0xd, 1).map_err(invalid)?[0];
    let class = ControllerClass::for_type(type_id);
    let parameter_len = parameter_bytes(parameter_kind, slot, type_id);
    let body_start = 0x10usize
        .checked_add(parameter_len)
        .ok_or_else(|| invalid("FAS parameter block overflow"))?;
    if body_start > size_usize {
        return Err(invalid("FAS parameter block exceeds channel record"));
    }
    let parameter = data
        .get(0x10..body_start)
        .ok_or_else(|| invalid("FAS parameter block outside record"))?;
    let body = data
        .get(body_start..)
        .ok_or_else(|| invalid("FAS key block outside record"))?;
    let keys = usize::try_from(key_count).unwrap_or(0);
    if keys > *remaining_keys {
        return Err(invalid("FAS control point budget exceeded"));
    }
    let (decoded, consumed) = if keys == 0 {
        (Keys::Undecoded, 0)
    } else if parameter_kind == 1 {
        let consumed = match type_id {
            25 => 16,
            26 => keys
                .checked_mul(20)
                .ok_or_else(|| invalid("FAS link block overflow"))?,
            27 => 24,
            _ => 0,
        };
        if consumed > body.len() {
            return Err(invalid("FAS name control points exceed channel record"));
        }
        (decode_named(type_id, body, keys)?, consumed)
    } else {
        match class.and_then(ControllerClass::key_stride) {
            Some(stride) => {
                let consumed = keys
                    .checked_mul(stride)
                    .ok_or_else(|| invalid("FAS key block overflow"))?;
                if consumed > body.len() {
                    return Err(invalid("FAS key block exceeds channel record"));
                }
                let class = class.ok_or_else(|| invalid("FAS controller class missing"))?;
                (decode_keys(class, body, keys, stride)?, consumed)
            }
            None => (Keys::Undecoded, 0),
        }
    };
    *remaining_keys -= keys;
    let spare = body
        .get(consumed..)
        .ok_or_else(|| invalid("FAS spare block outside record"))?;
    Ok(Channel {
        offset,
        raw_out_of_range: header.array(0).map_err(invalid)?,
        axis: header.bytes(2, 1).map_err(invalid)?[0],
        slot,
        type_id,
        key_count,
        size,
        per_object_flag: header.bytes(0xc, 1).map_err(invalid)?[0],
        parameter_kind,
        unknown_0e: header.array(0xe).map_err(invalid)?,
        class,
        parameter: parameter.into(),
        keys: decoded,
        spare: spare.into(),
        data: data.into(),
    })
}

fn parse_track<'a>(
    package: &'a [u8],
    offset: usize,
    remaining_channels: &mut usize,
    remaining_keys: &mut usize,
) -> io::Result<Track<'a>> {
    let reader = Reader::new(package);
    let record = Reader::new(reader.bytes(offset, 0x20).map_err(invalid)?);
    let channel_count = i16_at(record, 0x14)?;
    let declared = usize::try_from(channel_count).unwrap_or(0);
    if declared > *remaining_channels {
        return Err(invalid("FAS channel budget exceeded"));
    }
    *remaining_channels -= declared;
    let mut channels = Vec::new();
    reserve(&mut channels, declared)?;
    let mut cursor = offset
        .checked_add(0x20)
        .ok_or_else(|| invalid("FAS track cursor overflow"))?;
    for _ in 0..declared {
        let channel = parse_channel(package, cursor, remaining_keys)?;
        cursor = cursor
            .checked_add(usize::try_from(channel.size).map_err(|_| invalid("FAS size overflow"))?)
            .ok_or_else(|| invalid("FAS channel cursor overflow"))?;
        channels.push(channel);
    }
    Ok(Track {
        offset,
        name: record.bytes(0, 0x10).map_err(invalid)?.into(),
        flags: record.u32(0x10).map_err(invalid)?,
        channel_count,
        unknown_16: record.u16(0x16).map_err(invalid)?,
        name_hash: record.u32(0x18).map_err(invalid)?,
        unknown_1c: record.u32(0x1c).map_err(invalid)?,
        channels,
    })
}

/// Decode the animation described by `header`, an `HFAS` segment of `package`.
pub fn parse_with_header<'a>(
    package: &'a [u8],
    header: &Segment<'a>,
    limits: Limits,
) -> io::Result<Animation<'a>> {
    if &header.magic != b"HFAS" {
        return Err(invalid("expected an HFAS segment"));
    }
    let header_offset = header
        .offset
        .checked_add(16)
        .ok_or_else(|| invalid("HFAS payload offset overflow"))?;
    let payload = Reader::new(header.payload());
    let track_count = payload.u32(0).map_err(invalid)?;
    let controller_count = payload.u32(4).map_err(invalid)?;
    let version = payload.u32(8).map_err(invalid)?;
    if version != HFAS_VERSION {
        return Err(invalid(format!("unsupported HFAS version {version}")));
    }
    let tracks_declared =
        usize::try_from(track_count).map_err(|_| invalid("HFAS track count overflow"))?;
    if tracks_declared > limits.tracks {
        return Err(invalid("HFAS track budget exceeded"));
    }
    let flags = payload.array::<2>(0x10).map_err(invalid)?;
    let header_unknown = payload.array::<14>(0x12).map_err(invalid)?;
    let mut track_offsets = Vec::new();
    reserve(&mut track_offsets, tracks_declared)?;
    for index in 0..tracks_declared {
        let at = index
            .checked_mul(4)
            .and_then(|n| n.checked_add(0x20))
            .ok_or_else(|| invalid("HFAS track table overflow"))?;
        track_offsets.push(payload.u32(at).map_err(invalid)?);
    }
    let mut tracks = Vec::new();
    reserve(&mut tracks, tracks_declared)?;
    let mut remaining_channels = limits.channels;
    let mut remaining_keys = limits.keys;
    for &offset in &track_offsets {
        let offset = usize::try_from(offset).map_err(|_| invalid("FAS track offset overflow"))?;
        tracks.push(parse_track(
            package,
            offset,
            &mut remaining_channels,
            &mut remaining_keys,
        )?);
    }
    Ok(Animation {
        header_offset,
        track_count,
        controller_count,
        version,
        duration: float_at(payload, 0x0c)?,
        flags,
        header_unknown,
        track_offsets,
        tracks,
    })
}

/// Walk `package` for its `HFAS` segment and decode the animation.
/// `Ok(None)` means the chain parsed but carries no animation header.
pub fn parse(
    package: &[u8],
    segment_limit: usize,
    limits: Limits,
) -> io::Result<Option<Animation<'_>>> {
    let segments = crate::chain::segments(package, segment_limit)?;
    match find_header(&segments) {
        Some(header) => Ok(Some(parse_with_header(package, header, limits)?)),
        None => Ok(None),
    }
}

#[cfg(test)]
#[path = "../tests/unit/fas/tests.rs"]
mod tests;
