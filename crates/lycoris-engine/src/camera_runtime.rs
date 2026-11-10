#[path = "camera_orbit.rs"]
pub mod orbit;
use crate::commands::DecodedCommand;
use std::io;

// ---------------------------------------------------------------------------
// Constants, each with the instruction that carries it
// ---------------------------------------------------------------------------

pub const SYNC_COUNT: f32 = 1.0;

pub const FIELD_250_FLOOR: f32 = 0.5;

pub const FIELD_250_CEILING: f32 = 44.0;

pub const UP_HINT_LIMIT: f32 = f32::from_bits(0x3f7f_be77);

pub const SCAN_CORRECTION: f32 = f32::from_bits(0x3f89_2492);

pub const ASPECT_FOUR_THIRDS: f32 = f32::from_bits(0x3faa_aaab);

pub const WIDESCREEN_ASPECT_GAIN: f32 = f32::from_bits(0x3faa_aaaa);

pub const WIDESCREEN_ANGLE_GAIN: f32 = f32::from_bits(0x3fe3_8e39);

pub const AUTO_NEAR_DIVISOR: f32 = 16.0;

pub const VIBRATION_PERIOD_FULL: f32 = f32::from_bits(0x40c9_0fdb);

pub const VIBRATION_PERIOD_HALF: f32 = f32::from_bits(0x4049_0fdb);

pub const VIBRATION_NOISE_MULTIPLIER: u32 = 1_664_525;

pub const VIBRATION_NOISE_INCREMENT: u32 = 0x3c6e_f35f;

/// USA gdwFastRandomSeed, shared with particles and facial animation.
pub const VIBRATION_NOISE_STATE: u32 = 0x0037_ede0;

/// A row-major 4x4, `row · (x, y, z, 1)` — the same shape as
/// `lycoris_assets::skin::MatrixRows`, which this crate cannot name.
pub type MatrixRows = [[f32; 4]; 4];

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Reported, never guessed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CameraDiagnostic {
    RlhCameraUnported,

    RailPoseUnavailable,

    AnimationPoseUnavailable,

    /// No longer raised: mode 5 runs CameraProcess_CharaPos. Kept so a
    /// recorded diagnostic list still decodes.
    CharacterPositionModeUnported,

    Suspended,

    CaptureSourceUnavailable,

    CaptureGroundHeightUnavailable,

    PivotCompositionUnverified,

    MultiKeyTangentUnverified,

    SetModeRefused(u8),

    CommandModeInert {
        opcode: u8,
        mode: u8,
    },

    TransformOrbitUnported,

    MoveSourceUnresolved(u8),

    TrigonometrySubstituted,

    VibrationNoiseSeedRequired,
    /// A camera opcode this module decodes into no request.
    CommandUnmodelled {
        opcode: u8,
        argument: u8,
    },
}

// ---------------------------------------------------------------------------
// Vector helpers, in the engine's own operand order
// ---------------------------------------------------------------------------

/// Three sub.s lanes (CalcTangent 2A83FC.. forms its differences this way).
fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    use crate::fall_control::ee;
    [
        ee::sub(a[0], b[0]),
        ee::sub(a[1], b[1]),
        ee::sub(a[2], b[2]),
    ]
}

/// The VU0 length (vmul.xyz, vadday.x, vmaddz.x, VSQRT) CCamera::Run
/// 1B4620..1B4640 forms.
fn length3(v: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    ee::vsqrt(ee::length2([v[0], v[1], v[2], 0.0]))
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

// ---------------------------------------------------------------------------
// The look-at basis
// ---------------------------------------------------------------------------

/// `CTargetObject::MakeMatrix` USA 269910 hands its `+0x214` roll unchanged to
/// `CMatrix::MakeLookAtMatrix` USA 1E8980, which post-multiplies the unrolled
/// basis by `[[c, s], [-s, c]]` from `precious_sincosf` (1E8AF0..1E8B24):
/// `right' = c*right - s*down`, `down' = s*right + c*down`.
pub fn look_at_world(eye: [f32; 3], target: [f32; 3], roll: f32) -> io::Result<MatrixRows> {
    // CTargetObject::MakeMatrix 2699CC..2699D4: sub.s target - eye per lane.
    let direction: [f32; 3] =
        std::array::from_fn(|lane| crate::fall_control::ee::sub(target[lane], eye[lane]));
    // A coincident eye and target is not refused: Normalize3's rsqrt.s of 0
    // is +Fmax and each zero lane times it stays zero, so retail goes on with
    // a zero forward, right and down (only column 3, the eye, survives).
    // MakeLookAtMatrix 1E89CC..1E8AD8 on COP1: Normalize3 1EB6A0 (mul.s,
    // adda.s/madd.s, rsqrt.s, mul.s), `abs.s`/`c.le.s` against the up-hint
    // limit, and each cross product lane as mula.s/msub.s.
    use crate::fall_control::ee;
    let ee_normalize3 = |v: [f32; 3]| {
        let inverse = ee::rsqrt(1.0, ee::length2([v[0], v[1], v[2], 0.0]));
        v.map(|lane| ee::mul(lane, inverse))
    };
    let ee_cross = |a: [f32; 3], b: [f32; 3]| {
        [
            ee::sub(ee::mul(a[1], b[2]), ee::mul(a[2], b[1])),
            ee::sub(ee::mul(a[2], b[0]), ee::mul(a[0], b[2])),
            ee::sub(ee::mul(a[0], b[1]), ee::mul(a[1], b[0])),
        ]
    };
    let forward = ee_normalize3(direction);
    let up = if ee::le(
        f32::from_bits(forward[1].to_bits() & 0x7fff_ffff),
        UP_HINT_LIMIT,
    ) {
        [0.0, -1.0, 0.0]
    } else {
        [0.0, 0.0, forward[1]]
    };
    let right = ee_normalize3(ee_cross(direction, up));
    let down = ee_cross(forward, right);
    let (right, down) = if roll == 0.0 {
        (right, down)
    } else {
        // 1E8AF0..1E8BCC: precious_sincosf 1E8D30, then the VU0 row times
        // the roll matrix (vmulax/vmadday): right*c + down*(-s) and
        // right*s + down*c.
        let [cosine, sine] = crate::head_look::precious_sincos(roll)?;
        (
            std::array::from_fn(|i| {
                ee::add(ee::mul(right[i], cosine), ee::mul(down[i], ee::neg(sine)))
            }),
            std::array::from_fn(|i| ee::add(ee::mul(right[i], sine), ee::mul(down[i], cosine))),
        )
    };
    Ok([
        [right[0], down[0], forward[0], eye[0]],
        [right[1], down[1], forward[1], eye[1]],
        [right[2], down[2], forward[2], eye[2]],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ControlPoint {
    pub frame: f32,
    pub value: [f32; 3],
    /// Used as the segment's `m1` when this key ends it.
    pub tangent_in: [f32; 3],
    /// Used as the segment's `m0` when this key starts it.
    pub tangent_out: [f32; 3],
}

impl ControlPoint {
    #[must_use]
    pub fn new(frame: f32, value: [f32; 3]) -> Self {
        Self {
            frame,
            value,
            tangent_in: [0.0; 3],
            tangent_out: [0.0; 3],
        }
    }
}

#[must_use]
pub fn hermite_coefficients(s: f32) -> [f32; 4] {
    let two_s = 2.0 * s;
    let minus_one = s - 1.0;
    [
        (minus_one * minus_one) * (1.0 + two_s),
        (s * s) * (3.0 - two_s),
        ((1.0 - s) * (1.0 - s)) * s,
        minus_one * (s * s),
    ]
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Controller {
    linear: bool,
    lanes: usize,
    points: Vec<ControlPoint>,
}

impl Controller {
    /// `lanes` is 3 for the vector kinds and 1 for the scalar ones; only the
    /// live lanes are interpolated, matching the two controller templates.
    pub fn new(linear: bool, lanes: usize, points: Vec<ControlPoint>) -> io::Result<Self> {
        if lanes != 1 && lanes != 3 {
            return Err(unsupported("a controller has one or three lanes"));
        }
        Ok(Self {
            linear,
            lanes,
            points,
        })
    }

    #[must_use]
    pub fn linear(&self) -> bool {
        self.linear
    }

    #[must_use]
    pub fn points(&self) -> &[ControlPoint] {
        &self.points
    }

    #[must_use]
    pub fn last_frame(&self) -> f32 {
        self.points.last().map_or(0.0, |point| point.frame)
    }

    #[must_use]
    pub fn value(&self, t: f32) -> [f32; 3] {
        let Some(first) = self.points.first() else {
            return [0.0; 3];
        };
        let Some(last) = self.points.last() else {
            return [0.0; 3];
        };
        if self.points.len() == 1 || t <= first.frame {
            return first.value;
        }
        if t >= last.frame {
            return last.value;
        }
        let mut index = 0;
        for (position, window) in self.points.windows(2).enumerate() {
            if t >= window[0].frame && t < window[1].frame {
                index = position;
                break;
            }
        }
        let start = self.points[index];
        let end = self.points[index + 1];
        let span = end.frame - start.frame;
        let span = if span == 0.0 { 1.0 } else { span };
        let s = (t - start.frame) / span;
        let mut out = start.value;
        if self.linear {
            for (lane, slot) in out.iter_mut().enumerate().take(self.lanes) {
                *slot = start.value[lane] + (end.value[lane] - start.value[lane]) * s;
            }
        } else {
            let coefficients = hermite_coefficients(s);
            for (lane, slot) in out.iter_mut().enumerate().take(self.lanes) {
                *slot = coefficients[0] * start.value[lane]
                    + coefficients[1] * end.value[lane]
                    + coefficients[2] * start.tangent_out[lane]
                    + coefficients[3] * end.tangent_in[lane];
            }
        }
        out
    }
}

pub fn calc_tangent_scalar(points: &mut [ControlPoint], ease_in: bool, ease_out: bool) {
    if points.len() < 3 {
        return;
    }
    use crate::fall_control::ee;
    let count = points.len();
    let mut first = 0;
    let mut limit = count;
    // 2A7F94..2A7FA0 / 2A7FD8..2A7FE4: sub.s, mul.s by 3.0, add.s.
    let virtual_first = if ease_in {
        ee::add(
            ee::mul(ee::sub(points[0].value[0], points[1].value[0]), 3.0),
            points[2].value[0],
        )
    } else {
        points[0].tangent_in = [0.0; 3];
        points[0].tangent_out = [0.0; 3];
        first = 1;
        0.0
    };
    let virtual_last = if ease_out {
        ee::add(
            ee::mul(
                ee::sub(points[count - 1].value[0], points[count - 2].value[0]),
                3.0,
            ),
            points[count - 3].value[0],
        )
    } else {
        points[count - 1].tangent_in = [0.0; 3];
        points[count - 1].tangent_out = [0.0; 3];
        limit = count - 1;
        0.0
    };
    for index in first..limit {
        let (before, after) = if index == 0 {
            (
                ee::sub(points[0].value[0], virtual_first),
                ee::sub(points[1].value[0], points[0].value[0]),
            )
        } else if index == count - 1 {
            (
                ee::sub(points[index].value[0], points[index - 1].value[0]),
                ee::sub(virtual_last, points[index].value[0]),
            )
        } else {
            (
                ee::sub(points[index].value[0], points[index - 1].value[0]),
                ee::sub(points[index + 1].value[0], points[index].value[0]),
            )
        };
        // CalcTangent(CFloatHermiteController*) 2A8080..2A80B4: `c.eq.s 0`
        // on both, then mula.s/madd.s squares div.s by the add.s sum.
        let tangent = if ee::eq(0.0, before) || ee::eq(0.0, after) {
            0.0
        } else {
            ee::div(
                ee::add(ee::mul(before, before), ee::mul(after, after)),
                ee::add(before, after),
            )
        };
        points[index].tangent_in[0] = tangent;
        points[index].tangent_out[0] = tangent;
    }
}

pub fn calc_tangent_vector(points: &mut [ControlPoint], ease_in: bool, ease_out: bool) {
    if points.len() < 3 {
        return;
    }
    use crate::fall_control::ee;
    let count = points.len();
    let mut first = 0;
    let mut limit = count;
    let mut virtual_first = [0.0f32; 3];
    let mut virtual_last = [0.0f32; 3];
    // 2A81A4..2A822C / 2A82DC..2A8364: sub.s, mul.s by 3.0, add.s.
    if ease_in {
        for (lane, slot) in virtual_first.iter_mut().enumerate() {
            *slot = ee::add(
                ee::mul(ee::sub(points[0].value[lane], points[1].value[lane]), 3.0),
                points[2].value[lane],
            );
        }
    } else {
        points[0].tangent_in = [0.0; 3];
        points[0].tangent_out = [0.0; 3];
        first = 1;
    }
    if ease_out {
        for (lane, slot) in virtual_last.iter_mut().enumerate() {
            *slot = ee::add(
                ee::mul(
                    ee::sub(points[count - 1].value[lane], points[count - 2].value[lane]),
                    3.0,
                ),
                points[count - 3].value[lane],
            );
        }
    } else {
        points[count - 1].tangent_in = [0.0; 3];
        points[count - 1].tangent_out = [0.0; 3];
        limit = count - 1;
    }
    for index in first..limit {
        let (before, after) = if index == 0 {
            (
                subtract(points[0].value, virtual_first),
                subtract(points[1].value, points[0].value),
            )
        } else if index == count - 1 {
            (
                subtract(points[index].value, points[index - 1].value),
                subtract(virtual_last, points[index].value),
            )
        } else {
            (
                subtract(points[index].value, points[index - 1].value),
                subtract(points[index + 1].value, points[index].value),
            )
        };
        // CalcTangent(CVectorHermiteController*) 2A8658..2A87CC: VU0 squared
        // lengths, `c.eq.s 0` on each, sqrt.s, each vector mul.s by the other's
        // length, one div.s 1.0 / (sum), the add.s lanes mul.s by it.
        let before_squared = ee::length2([before[0], before[1], before[2], 0.0]);
        let after_squared = ee::length2([after[0], after[1], after[2], 0.0]);
        let mut tangent = [0.0f32; 3];
        if !ee::eq(0.0, before_squared) && !ee::eq(0.0, after_squared) {
            let before_length = ee::sqrt(before_squared);
            let after_length = ee::sqrt(after_squared);
            let reciprocal = ee::div(1.0, ee::add(before_length, after_length));
            for lane in 0..3 {
                tangent[lane] = ee::mul(
                    ee::add(
                        ee::mul(before[lane], after_length),
                        ee::mul(after[lane], before_length),
                    ),
                    reciprocal,
                );
            }
        }
        points[index].tangent_in = tangent;
        points[index].tangent_out = tangent;
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraRate {
    controller: Controller,
    time: f32,
    speed: f32,
    end: f32,
}

impl CameraRate {
    #[must_use]
    pub fn new(controller: Controller, end: f32) -> Self {
        Self {
            controller,
            time: 0.0,
            speed: 1.0,
            end,
        }
    }

    #[must_use]
    pub fn time(&self) -> f32 {
        self.time
    }

    #[must_use]
    pub fn end(&self) -> f32 {
        self.end
    }

    #[must_use]
    pub fn controller(&self) -> &Controller {
        &self.controller
    }

    pub fn run(&mut self, sync_count: f32) -> bool {
        if self.time < self.end {
            if self.time >= 0.0 {
                self.time += self.speed * sync_count;
            }
            return true;
        }
        false
    }

    #[must_use]
    pub fn value(&self) -> [f32; 3] {
        self.controller.value(self.time)
    }
}

pub const AUTO_RATE_END_MARGIN: f32 = f32::from_bits(0x3dcc_cccd);

pub const SCRIPT_COLOUR_SCALE: f32 = f32::from_bits(0x3b80_8081);

pub const ENVIRONMENT_COLOUR_SCALE: f32 = 255.0;

pub const CLEAR_ENVIRONMENT_ALPHA: u8 = 128;

pub const CREATE_TREE_CLEAR_ALPHA: u8 = 127;

pub const FOG_ANIM_KEEP_RUNNING: u32 = 0x0100_0000;

#[must_use]
pub fn environment_colour_word(colour: [f32; 3]) -> u32 {
    let mut word = 0u32;
    for (lane, value) in colour.iter().enumerate() {
        let byte = if value
            .partial_cmp(&0.0)
            .is_none_or(std::cmp::Ordering::is_lt)
        {
            0u32
        } else if *value >= 1.0 {
            255
        } else {
            // The exact product of two f32 significands fits in f64. Truncating
            // that product to an integer is identical to the EE's `mul.s`
            // toward zero followed by `cvt.w.s`, without an intervening host
            // round-to-nearest that could cross an integer boundary.
            (f64::from(*value) * f64::from(ENVIRONMENT_COLOUR_SCALE)) as u32
        };
        word |= byte << (8 * lane);
    }
    word
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FogColourAnim {
    flags: u32,
    rate: CameraRate,
}

impl FogColourAnim {
    pub fn set_param(flags: u32, duration: f32, from: [f32; 3], to: [f32; 3]) -> io::Result<Self> {
        if !duration.is_finite() {
            return Err(unsupported(
                "a fog colour animation needs a finite duration",
            ));
        }
        // `byte[+0x01] & 3` — flags bits 8 and 9 — chooses the Hermite pool;
        // zero takes the linear one. Two keys with no tangents make the two
        // pools agree anyway, so the bit is carried, not assumed away.
        let linear = (flags >> 8) & 3 == 0;
        let controller = Controller::new(
            linear,
            3,
            vec![
                ControlPoint::new(0.0, from),
                ControlPoint::new(duration, to),
            ],
        )?;

        let rate = CameraRate::new(controller, duration + AUTO_RATE_END_MARGIN);
        Ok(Self { flags, rate })
    }

    #[must_use]
    pub fn flags(&self) -> u32 {
        self.flags
    }

    #[must_use]
    pub fn rate(&self) -> &CameraRate {
        &self.rate
    }

    pub fn run(&mut self, sync_count: f32) -> [f32; 3] {
        self.rate.run(sync_count);
        self.rate.value()
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        self.rate.time() >= self.rate.end()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum MoveKind {
    CameraPosition = 0,

    TargetPosition = 1,

    ZoomBase = 2,

    Scale254 = 3,

    Roll = 4,

    Fov = 5,

    Field250 = 6,

    Field244 = 7,
}

impl MoveKind {
    #[must_use]
    pub fn from_index(index: u32) -> Option<Self> {
        Some(match index {
            0 => Self::CameraPosition,
            1 => Self::TargetPosition,
            2 => Self::ZoomBase,
            3 => Self::Scale254,
            4 => Self::Roll,
            5 => Self::Fov,
            6 => Self::Field250,
            7 => Self::Field244,
            _ => return None,
        })
    }

    /// Kinds 0 and 1 interpolate a position; 2..7 a scalar.
    #[must_use]
    pub fn is_vector(self) -> bool {
        matches!(self, Self::CameraPosition | Self::TargetPosition)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoveRecord {
    pub position: [i16; 3],
    pub scalar: f32,
    pub frames: u16,
}

impl MoveRecord {
    #[must_use]
    pub fn position(position: [i16; 3], frames: u16) -> Self {
        Self {
            position,
            scalar: 0.0,
            frames,
        }
    }

    #[must_use]
    pub fn scalar(scalar: f32, frames: u16) -> Self {
        Self {
            position: [0; 3],
            scalar,
            frames,
        }
    }

    /// The two words the engine's handler reads verbatim.
    #[must_use]
    pub fn from_words(low: u32, high: u32) -> Self {
        Self {
            position: [
                low as u16 as i16,
                (low >> 16) as u16 as i16,
                high as u16 as i16,
            ],
            scalar: f32::from_bits(low),
            frames: (high >> 16) as u16,
        }
    }

    fn value(self, kind: MoveKind) -> [f32; 3] {
        if kind.is_vector() {
            [
                f32::from(self.position[0]),
                f32::from(self.position[1]),
                f32::from(self.position[2]),
            ]
        } else {
            [self.scalar, 0.0, 0.0]
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct MoveFlags(pub u32);

impl MoveFlags {
    #[must_use]
    pub fn linear(self) -> bool {
        self.0 & 2 != 0
    }

    #[must_use]
    pub fn ease_in(self) -> bool {
        self.0 & 4 != 0
    }

    #[must_use]
    pub fn ease_out(self) -> bool {
        self.0 & 8 != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CapturedObject {
    pub world: MatrixRows,
    pub ground_height: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CharacterCapture {
    pub flags_04: u8,

    pub flags_05: u8,
    /// `+0x06` bit 0: the y lane is taken from the background height query.
    pub flags_06: u8,
    /// `+0x0C`, the remaining life in frames.
    pub life_0c: f32,

    pub position_10: [f32; 4],

    pub offset_20: [f32; 4],
    /// `+0x30`, the captured posture quaternion.
    pub posture_30: [f32; 4],
    /// Native +40: authored quaternion applied to the captured posture.
    pub posture_offset_40: [f32; 4],
    /// `+0x50`, the source's world matrix as Capture_sub 291590..2915B0 last
    /// copied it; Initialize 291A84 and SetTargetCharacter 2911BC make it the
    /// unit matrix. CameraProcess_CharaPos reads it as system+0x90.
    #[serde(default = "unit_matrix")]
    pub matrix_50: MatrixRows,
}

fn unit_matrix() -> MatrixRows {
    crate::dynamics::IDENTITY
}

impl Default for CharacterCapture {
    fn default() -> Self {
        Self {
            flags_04: 0,
            flags_05: 0,
            flags_06: 0,
            life_0c: 0.0,
            position_10: [0.0; 4],
            offset_20: [0.0; 4],
            posture_30: [0.0, 0.0, 0.0, 1.0],
            posture_offset_40: [0.0, 0.0, 0.0, 1.0],
            matrix_50: unit_matrix(),
        }
    }
}

impl CharacterCapture {
    /// CCharacterCapture::Initialize 291A40..291A98. It does not write +0x10,
    /// which CameraProcess_CharaPos 27896C reads whether or not a capture ran.
    pub fn reset(&mut self) {
        *self = Self {
            position_10: self.position_10,
            ..Self::default()
        };
    }

    pub fn enable_position(&mut self, x: bool, y: bool, z: bool) {
        self.flags_04 &= !0x38;
        self.flags_04 |= u8::from(x) << 3;
        self.flags_04 |= u8::from(y) << 4;
        self.flags_04 |= u8::from(z) << 5;
        self.flags_04 &= !0x04;
        self.flags_04 |= u8::from(x || y || z) << 2;
    }

    pub fn enable_posture(&mut self, x: bool, y: bool, z: bool) {
        self.flags_05 &= !0x07;
        self.flags_05 |= u8::from(x);
        self.flags_05 |= u8::from(y) << 1;
        self.flags_05 |= u8::from(z) << 2;
        self.flags_04 &= !0x80;
        self.flags_04 |= u8::from(x || y || z) << 7;
    }

    fn capture(
        &mut self,
        source: Option<CapturedObject>,
        sync_count: f32,
        diagnostics: &mut Vec<CameraDiagnostic>,
    ) -> bool {
        self.flags_05 &= !0x10;
        if self.life_0c <= 0.0 {
            return false;
        }
        let captured = source.is_some();
        let source = match source {
            // Capture_sub 291588..2915B0: MakeMatrixEx's +0x90 becomes +0x50.
            Some(source) => source,
            // Capture 2919C0..2919DC: Capture_sub returned -1 (no character,
            // no model): +0x50 becomes the unit matrix, +0x10 and +0x30 are
            // zeroed with +0x3C = 1.0, and Calculate and the life count still
            // run (2919E0..291A08). +0x05 bit 4 stays clear, so it returns 0.
            None => {
                self.position_10 = [0.0; 4];
                self.posture_30 = [0.0, 0.0, 0.0, 1.0];
                CapturedObject {
                    world: unit_matrix(),
                    ground_height: None,
                }
            }
        };
        self.matrix_50 = source.world;

        if self.flags_04 & 0x04 != 0 {
            let offset = if self.flags_04 & 0x40 != 0 {
                let mut rotated = [0.0f32; 4];
                for (lane, row) in source.world.iter().enumerate() {
                    rotated[lane] = row[0] * self.offset_20[0]
                        + row[1] * self.offset_20[1]
                        + row[2] * self.offset_20[2]
                        + row[3] * self.offset_20[3];
                }
                rotated
            } else {
                self.offset_20
            };
            self.position_10[0] = if self.flags_04 & 0x08 != 0 {
                source.world[0][3] + offset[0]
            } else {
                0.0
            };
            self.position_10[2] = if self.flags_04 & 0x20 != 0 {
                source.world[2][3] + offset[2]
            } else {
                0.0
            };
            self.position_10[1] = if self.flags_04 & 0x10 != 0 {
                let mut base = source.world[1][3];
                if self.flags_06 & 1 != 0 {
                    match source.ground_height {
                        Some(height) => base = height,
                        None => {
                            diagnostics.push(CameraDiagnostic::CaptureGroundHeightUnavailable);
                        }
                    }
                }
                base + offset[1]
            } else {
                0.0
            };
        }

        if self.flags_04 & 0x80 != 0 {
            // Calculate291790..2918BC: full source world rotation, followed
            // by the native offset*source quaternion product and Normalize.
            let posture = crate::dynamics::quaternion_from_matrix(&source.world);
            self.posture_30 = crate::dynamics::normalize(crate::dynamics::quaternion_multiply(
                self.posture_offset_40,
                posture,
            ));
        }

        if self.flags_05 & 0x80 == 0 {
            self.life_0c -= sync_count;
        }
        if !captured {
            return false;
        }
        self.flags_05 |= 0x10;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VibrationVector {
    /// `+0x04`: bit 0/1/2 write x/y/z; bit 3 wraps at pi instead of 2 pi;
    /// bit 4 steps the frequency once per wrap instead of per frame; bit 5 does
    /// the same for the amplitude; bit 6 ends the shake when the amplitude
    /// changes sign; bit 7 uses `cos` instead of `sin`.
    pub attribute: u8,

    pub mode: u8,

    /// The retained third POSVIB_ATTR byte (`+0x06`).
    pub reserved_06: u8,

    pub control: u8,
    /// `+0x08`: frame life for mode0; raw signed integer bits otherwise.
    pub life: f32,
    /// `+0x0C`.
    pub phase: f32,
    /// `+0x10`.
    pub frequency: f32,
    /// `+0x14`.
    pub frequency_delta: f32,
    /// `+0x18`.
    pub amplitude: f32,
    /// `+0x1C`.
    pub amplitude_delta: f32,
    /// `+0x20`.
    pub noise_amplitude: f32,
    /// `+0x24`.
    pub noise_threshold: f32,
    /// `+0x40`, the quad the manager sums.
    pub output: [f32; 4],
}

impl Default for VibrationVector {
    fn default() -> Self {
        Self {
            attribute: 0,
            mode: 0,
            reserved_06: 0,
            control: 0,
            life: 0.0,
            phase: 0.0,
            frequency: 0.0,
            frequency_delta: 0.0,
            amplitude: 0.0,
            amplitude_delta: 0.0,
            noise_amplitude: 0.0,
            noise_threshold: 0.0,
            output: [0.0; 4],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct VibrationNoise(pub u32);

impl VibrationNoise {
    fn draw(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(VIBRATION_NOISE_MULTIPLIER)
            .wrapping_add(VIBRATION_NOISE_INCREMENT);
        f32::from_bits((self.0 & 0x007f_ffff) | 0x3f80_0000) - 1.0
    }
}

impl VibrationVector {
    /// USA Command57/4A select the matching SetParam overload from attr byte1.
    /// Mode1 preserves the integer operand; modes2/3 install a positive latch.
    /// The unused byte and control byte remain part of the native four-byte word.
    pub fn from_script_words(attribute: u32, life_raw: u32, parameters: [f32; 6]) -> Self {
        let [attribute, mode, reserved_06, control] = attribute.to_le_bytes();
        let [
            frequency,
            frequency_delta,
            amplitude,
            amplitude_delta,
            noise_amplitude,
            noise_threshold,
        ] = parameters;
        Self {
            attribute,
            mode,
            reserved_06,
            control,
            life: f32::from_bits(if mode & 3 >= 2 { 1 } else { life_raw }),
            phase: 0.0,
            frequency: frequency.abs(),
            frequency_delta,
            amplitude,
            amplitude_delta,
            noise_amplitude: noise_amplitude.abs(),
            noise_threshold: noise_threshold.abs(),
            output: [0.0; 4],
        }
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(u32::from_le_bytes([
            self.attribute,
            self.mode,
            self.reserved_06,
            self.control,
        ]));
        for value in [
            self.life,
            self.phase,
            self.frequency,
            self.frequency_delta,
            self.amplitude,
            self.amplitude_delta,
            self.noise_amplitude,
            self.noise_threshold,
        ]
        .into_iter()
        .chain(self.output)
        {
            word(value.to_bits());
        }
    }

    pub fn run(
        &mut self,
        sync_count: f32,
        noise: &mut VibrationNoise,
        _diagnostics: &mut Vec<CameraDiagnostic>,
    ) -> bool {
        self.output = [0.0; 4];
        if self.mode & 3 == 0 {
            if self.life <= 0.0 {
                return false;
            }
        } else if (self.life.to_bits() as i32) <= 0 {
            return false;
        }

        let step = if self.control & 0x40 != 0 {
            0.0
        } else {
            sync_count
        };
        let period = if self.attribute & 0x08 != 0 {
            VIBRATION_PERIOD_HALF
        } else {
            VIBRATION_PERIOD_FULL
        };
        self.phase += self.frequency * step;
        let previous_amplitude = self.amplitude;
        if matches!(
            self.phase.partial_cmp(&period),
            None | Some(std::cmp::Ordering::Greater)
        ) {
            self.phase %= period;
            if self.attribute & 0x10 != 0 {
                self.frequency += self.frequency_delta;
            }
            if self.attribute & 0x20 != 0 {
                self.amplitude += self.amplitude_delta;
            }
            if self.mode & 3 == 1 {
                self.life = f32::from_bits(self.life.to_bits().wrapping_sub(1));
            }
        }
        if self.attribute & 0x10 == 0 {
            self.frequency += self.frequency_delta * step;
        }
        if self.attribute & 0x20 == 0 {
            self.amplitude += self.amplitude_delta * step;
        }
        if self.mode & 3 == 0 {
            self.life -= step;
        }
        if self.attribute & 0x40 != 0
            && previous_amplitude.is_sign_negative() != self.amplitude.is_sign_negative()
        {
            self.life = 0.0;
        }

        let value = if self.life.to_bits() & 0x7fff_ffff == 0 {
            0.0
        } else {
            // The existing polynomial transcribes USA fast_sinf1E9220 and
            // fast_cosf1E9060, which Run calls at2BE84C/2BE860.
            let [cosine, sine] = crate::particles::math::fast_sincos(self.phase);
            let wave = if self.attribute & 0x80 != 0 {
                cosine
            } else {
                sine
            };
            let mut wave = wave;
            if self.noise_amplitude != 0.0 {
                // The World lends the same gdwFastRandomSeed as particles,
                // face animation and background vibration, in task order.
                if noise.draw() < self.noise_threshold {
                    let kick = self.noise_amplitude * noise.draw();
                    if self.control & 0x80 != 0 {
                        wave -= kick;
                    } else {
                        wave += kick;
                    }
                    self.control = (self.control & 0x7f) | ((!(self.control >> 7) & 1) << 7);
                }
            }
            wave * previous_amplitude
        };
        if self.attribute & 1 != 0 {
            self.output[0] = value;
        }
        if self.attribute & 2 != 0 {
            self.output[1] = value;
        }
        if self.attribute & 4 != 0 {
            self.output[2] = value;
        }
        true
    }
}

fn run_vibration_list(
    elements: &mut Vec<VibrationVector>,
    sync_count: f32,
    noise: &mut VibrationNoise,
    diagnostics: &mut Vec<CameraDiagnostic>,
) -> [f32; 4] {
    let mut accumulator = [0.0f32; 4];
    let mut alive = Vec::new();
    for mut element in elements.drain(..) {
        let live = element.run(sync_count, noise, diagnostics);
        accumulator[0] += element.output[0];
        accumulator[1] += element.output[1];
        accumulator[2] += element.output[2];
        accumulator[3] = element.output[3];
        if live {
            alive.push(element);
        }
    }
    *elements = alive;
    accumulator
}

// ---------------------------------------------------------------------------
// Objects and lens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneObject {
    pub position: [f32; 3],
    pub pivot: [f32; 4],
    /// Native +D0 rotation/scale, without this object's pivot. A position-only
    /// provider does not qualify this basis for use as a hierarchy parent.
    pub basis: Option<[[f32; 3]; 3]>,
    /// Native +40 scale retained when SetPosture replaces only +30.
    pub scale: [f32; 3],
    /// Native +30 quaternion that +D0 was built from; `None` where the
    /// provider qualified no basis. SetScale alone (1AD9F0) keeps it, so
    /// MakeMatrix 1CEB70 rebuilds +D0 from it and the new +40.
    pub posture: Option<[f32; 4]>,
}

impl Default for SceneObject {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            pivot: [0.0, 0.0, 0.0, 1.0],
            basis: Some([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            scale: [1.0; 3],
            posture: Some([0.0, 0.0, 0.0, 1.0]),
        }
    }
}

impl SceneObject {
    #[must_use]
    pub fn world_position(&self) -> [f32; 3] {
        match self.basis {
            Some(basis) => std::array::from_fn(|row| {
                ((self.pivot[0] * basis[row][0] + self.pivot[1] * basis[row][1])
                    + self.pivot[2] * basis[row][2])
                    + self.position[row]
            }),
            None => std::array::from_fn(|row| self.position[row] + self.pivot[row]),
        }
    }

    /// USA CHierarchicalObject::MakeMatrix1CEAF0 passes parent+D0, never
    /// parent+90: the parent's pivot does not move a child's origin.
    pub fn transform_child(&self, position: [f32; 3]) -> io::Result<[f32; 3]> {
        let basis = self.basis.ok_or_else(|| {
            unsupported("camera hierarchy parent has no qualified rotation/scale basis")
        })?;
        let world = std::array::from_fn(|row| {
            ((position[0] * basis[row][0] + position[1] * basis[row][1])
                + position[2] * basis[row][2])
                + self.position[row]
        });
        if world.iter().all(|value| value.is_finite()) {
            Ok(world)
        } else {
            Err(unsupported(
                "camera hierarchy parent produced a nonfinite position",
            ))
        }
    }

    /// MakeMatrix 1CEB70..1CEB8C: +D0 is the +30 quaternion's rows with
    /// each column times +40, as `compose_node` builds a parentless base.
    fn rebuild_basis(&mut self) {
        self.basis = self.posture.map(|posture| {
            let rows = crate::dynamics::quaternion_rows(posture, [0.0; 3]);
            std::array::from_fn(|row| {
                std::array::from_fn(|column| rows[row][column] * self.scale[column])
            })
        });
    }

    pub(crate) fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for value in self.position.into_iter().chain(self.pivot) {
            word(value.to_bits());
        }
        for value in self.scale {
            word(value.to_bits());
        }
        word(u32::from(self.basis.is_some()));
        if let Some(basis) = self.basis {
            for value in basis.into_iter().flatten() {
                word(value.to_bits());
            }
        }
        word(u32::from(self.posture.is_some()));
        if let Some(posture) = self.posture {
            for value in posture {
                word(value.to_bits());
            }
        }
    }
}

/// Command51 retains an object pointer. Retargeting +14 changes the look-at
/// object, while +208 keeps the former object until an explicit parent write.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum CameraParent {
    CurrentTarget,
    RetainedTarget(SceneObject),
}

/// The active camera's CTargetObject +0x210.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CameraLook {
    /// The object at +0x14.
    Target,
    /// Another object, as it is now.
    Object(SceneObject),
    /// 0, the constructor's (CCamera::CCamera 1B5364): MakeMatrix 26992C
    /// falls to CHierarchicalObject::MakeMatrix, so the view is the camera's
    /// own world matrix.
    Posture,
}

/// What CameraProcess's MakeMatrix leaves for CCamera::Run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct CameraView {
    eye: [f32; 3],
    /// The +0x210 object's world, or for a posture view the point one +z
    /// basis column ahead of the eye, where the view looks.
    target: [f32; 3],
    world: MatrixRows,
    roll: f32,
    /// +0x210 is nonzero, which CCamera::Run's +0x244 needs (1B4588).
    looks_at: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraLens {
    pub roll_214: f32,

    pub distance_244: f32,
    /// `+0x250`, clamped to `[0.5, 44.0]`.
    pub field_250: f32,
    /// `+0x254`.
    pub scale_254: f32,

    pub scale_258: f32,
    /// `+0x260`, the field of view in radians.
    pub angle_260: f32,
    /// `+0x274`, the clip-vector scale an RMAC authored.
    pub field_274: f32,

    pub ratio_27c: f32,
    /// `+0x290`, the GS window minimum with the near plane in its z lane.
    pub viewport_290: [f32; 4],
    /// `+0x2A0`, the maximum with the far plane.
    pub viewport_2a0: [f32; 4],

    pub flag_3dd: u8,

    pub track_3de: bool,

    pub manager_3e0: bool,
    pub manager_3e1: bool,
    /// `+0x3F0`, the horizontal screen offset MakeCameraMatrix 1B4E20 and
    /// MakeOffsetedMatrix 1B4C00 read; the constructor zeroes it (1B554C)
    /// and SetValue types 93/94 (223580/2235D8) store it.
    pub shake_3f0: f32,
    /// This CCamera's own FOGCOL +0x540 and fog rates +0x550/+0x554 as
    /// SetValue types 82-88 left them: per-object fields, so a camera kept
    /// while another is active keeps them, and a new one has none.
    pub fog: CameraFogStores,
    /// +0x284/+0x288 and the +0x3CC/+0x3D0 words MakeCameraMatrix reads, as
    /// a SetValue stored them; `None` leaves the renderer's own placement.
    pub centre_284: Option<f32>,
    pub centre_288: Option<f32>,
    pub depth_3cc: Option<u32>,
    pub depth_3d0: Option<u32>,
    /// +0x3C8, the +0x3D4 word and the bytes +0x3D8..+0x3DF CCameraManager::
    /// Run (1B5B48) and PrepareCameraForRendering (+0x3DC, 1B4BD4) read, as
    /// a SetValue stored them; `None` leaves the constructor's (1B53CC..
    /// 1B53F4). +0x3DD and +0x3DE also land in `flag_3dd` and `track_3de`.
    pub dof_3c8: Option<f32>,
    pub word_3d4: Option<u32>,
    pub stored_3d8: [Option<u8>; 8],
    /// +0x244 as CCameraManager::Run's depth of field block read it (1B5E4C)
    /// when CAutoFocus::Run (task level 0x0E, after the manager's 8) wrote
    /// +0x244 later in the same frame (1B3838); `None` when it did not.
    #[serde(default)]
    pub dof_focus_244: Option<f32>,
}

pub const DEFAULT_CAMERA_ANGLE: f32 = f32::from_bits(0x3f32_b8c2);

impl CameraLens {
    #[must_use]
    pub fn background_defaults(width: i16, height: i16) -> Self {
        let half_width = (i32::from(width) / 2) as f32;
        let half_height = (i32::from(height) / 2) as f32;
        Self {
            roll_214: 0.0,
            distance_244: 0.0,
            field_250: 1.0,
            scale_254: 1.0,
            scale_258: 1.0,
            angle_260: DEFAULT_CAMERA_ANGLE,
            field_274: 0.5,
            ratio_27c: system_aspect(width, height),
            viewport_290: [2048.0 - half_width, 2048.0 - half_height, 100.0, 1.0],
            viewport_2a0: [
                2048.0 + half_width,
                2048.0 + half_height,
                f32::from_bits(0x4b7f_e3d0),
                1.0,
            ],
            flag_3dd: 1,
            track_3de: false,
            manager_3e0: false,
            manager_3e1: false,
            shake_3f0: 0.0,
            fog: CameraFogStores::default(),
            centre_284: None,
            centre_288: None,
            depth_3cc: None,
            depth_3d0: None,
            dof_3c8: None,
            word_3d4: None,
            stored_3d8: [None; 8],
            dof_focus_244: None,
        }
    }

    #[must_use]
    pub fn from_authored(screen: [i16; 2], authored: AuthoredLens) -> Self {
        let mut lens = Self::background_defaults(screen[0], screen[1]);
        lens.apply_authored(authored);
        lens
    }

    pub fn apply_authored(&mut self, authored: AuthoredLens) {
        if authored.use_offsets != 0 {
            self.flag_3dd = 0;
            self.viewport_290[2] = authored.offset_298;
            self.viewport_2a0[2] = authored.offset_2a8;
        }
        self.field_274 = authored.field_274;
        self.angle_260 = authored.angle_260;
    }

    /// CCamera::CalcProjectorDistance USA1B5220..1B528C:
    /// `(+0x258 * +0x254 * (+0x2A0.x - +0x290.x) / 2) / tanf(+0x260 / 2)`,
    /// the distance at which the camera's screen width fills its view.
    #[must_use]
    pub fn calc_projector_distance(&self) -> f32 {
        use r5900::{add_register, div_register, mul_register};
        // 1B5248..1B5254: mul.s, sub.s, mul.s, div.s by 2.0.
        let scale = mul_register(self.scale_258, self.scale_254);
        let width = add_register(self.viewport_2a0[0], -self.viewport_290[0]);
        let half = div_register(mul_register(scale, width), 2.0);
        // 1B5260..1B527C: tanf(+0x260 / 2.0), then div.s.
        let tangent = libm::tanf(div_register(self.angle_260, 2.0));
        div_register(half, tangent)
    }
}

/// What CProjector::SyncCamera USA2177D0 stores into a projector that
/// follows a camera (projector +0x2C4 set, camera at +0x2B8), from the
/// camera's world matrix (+0x90, made first through vcall +0x60 when +0x61
/// is clear) and lens. CProjectorManager::Run 2175F0 calls it for every
/// projector with +0x2C4 before IncrementFrame and MakeProjectionMatrix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectorCameraSync {
    /// 217800..217838: vcall +0x20 SetPosition of the matrix translation
    /// (+0x9C, +0xAC, +0xBC) with w = 1.0.
    pub position: [f32; 4],
    /// 217828..217854: vcall +0x34 SetPosture of FromMatrix(+0x90).
    pub posture: [f32; 4],
    /// 217858..21787C: unless +0x2C5 is set, +0x218 = 2.0 *
    /// CalcProjectorDistance(camera); `None` leaves +0x218 alone.
    pub distance_218: Option<f32>,
}

/// CProjector::SyncCamera USA2177D0..21788C. `keep_distance` is the
/// projector's +0x2C5 byte.
#[must_use]
pub fn projector_sync_camera(
    camera_world: &MatrixRows,
    lens: &CameraLens,
    keep_distance: bool,
) -> ProjectorCameraSync {
    let position = [
        camera_world[0][3],
        camera_world[1][3],
        camera_world[2][3],
        1.0,
    ];
    let posture = crate::dynamics::quaternion_from_matrix(camera_world);
    let distance_218 =
        (!keep_distance).then(|| r5900::mul_register(2.0, lens.calc_projector_distance()));
    ProjectorCameraSync {
        position,
        posture,
        distance_218,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AuthoredLens {
    pub angle_260: f32,
    /// `+0x274`, the clip-vector scale.
    pub field_274: f32,
    /// Nonzero installs the authored near/far and clears `+0x3DD`.
    pub use_offsets: u32,
    /// `+0x298` when `use_offsets` is set.
    pub offset_298: f32,
    /// `+0x2A8` when `use_offsets` is set.
    pub offset_2a8: f32,
}

impl Default for CameraLens {
    fn default() -> Self {
        Self::background_defaults(576, 416)
    }
}

/// The EE COP1 float model. Rounding follows the console evidence in
/// `docs/development/audit/findings/ee-division-rounding.md` (every dump in
/// the repo): `add.s`/`sub.s`/`mul.s` (and the `madd.s` family) and
/// `cvt.s.w` truncate toward zero, the adder keeping one guard bit of the
/// smaller operand ([`r5900::add`]); `div.s` and `sqrt.s` round to nearest
/// (ties to even); `rsqrt.s` truncates both its root and its divide, whatever
/// the division mode. The VU0 macro VDIV/VSQRT/VRSQRT are not covered by that
/// evidence and keep the truncating `*_truncated` forms. There is no Inf or
/// NaN: a zero divisor gives +/-Fmax and an overflow clamps to +/-Fmax.
pub mod r5900 {
    /// The next `f32` toward zero — one ulp of magnitude removed, sign kept.
    fn toward_zero(value: f32) -> f32 {
        let bits = value.to_bits();
        let magnitude = bits & 0x7fff_ffff;
        if magnitude == 0 {
            return value;
        }
        f32::from_bits((bits & 0x8000_0000) | (magnitude - 1))
    }

    /// `mul.s`: the exact product truncated toward zero.
    ///
    /// `f32 * f32` needs 48 significand bits, so `f64` holds the product
    /// **exactly** and the only question is which way the narrowing goes.
    #[must_use]
    pub fn mul(a: f32, b: f32) -> f32 {
        let exact = f64::from(a) * f64::from(b);
        let nearest = exact as f32;
        if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
            toward_zero(nearest)
        } else {
            nearest
        }
    }

    /// `div.s`: the exact quotient rounded to nearest, ties to even, which is
    /// the dumps' division mode (ee-division-rounding.md cases A and B: the
    /// camera scale 0x44480001 and the fog key 0x3F139394 are nearest
    /// quotients). The host's `f32` division is exactly that rounding.
    #[must_use]
    pub fn div(a: f32, b: f32) -> f32 {
        a / b
    }

    /// The exact quotient truncated toward zero: VU0 VDIV as the port models
    /// it (the dumps do not cover VU0), and the divide inside `rsqrt.s`.
    ///
    /// The `f64` quotient is itself rounded, so the narrowing is corrected
    /// against the residual `a - q * b`, which is exact in `f64` (the product
    /// needs 48 bits and the subtraction cancels).
    #[must_use]
    pub fn div_truncated(a: f32, b: f32) -> f32 {
        let (a64, b64) = (f64::from(a), f64::from(b));
        let nearest = (a64 / b64) as f32;
        if !nearest.is_finite() || nearest == 0.0 {
            return nearest;
        }
        let residual = a64 - f64::from(nearest) * b64;
        // `nearest` overshot when the residual points against `a`: the product
        // passed `a` in `a`'s own direction.
        if residual != 0.0 && (residual < 0.0) != (a64 < 0.0) {
            toward_zero(nearest)
        } else {
            nearest
        }
    }

    /// The adder's operand alignment, PCSX2's `FPU_ADD_SUB`, which the dumps
    /// follow (ee-division-rounding.md "Screen matrix check": ScreenMatrix
    /// 1EBE78 `sub.s far - near` decides 18 + 20 dump words only this way).
    /// The operand with the smaller exponent is shifted right by the exponent
    /// difference `d` keeping one guard bit: its `d - 1` lowest word bits are
    /// cleared; at `d >= 25` even the hidden bit falls below the guard and the
    /// operand is a signed zero. The sum of the aligned operands is then
    /// chopped. Equal exponents align nothing.
    fn guard_align(a: u32, b: u32) -> (u32, u32) {
        let difference = ((a >> 23) & 0xff) as i32 - ((b >> 23) & 0xff) as i32;
        match difference {
            25.. => (a, b & 0x8000_0000),
            1..=24 => (a, b & (u32::MAX << (difference - 1) as u32)),
            -24..=-1 => (a & (u32::MAX << (-difference - 1) as u32), b),
            ..=-25 => (a & 0x8000_0000, b),
            0 => (a, b),
        }
    }

    /// `add.s` (and the add of `adda.s`/`madd.s`/`msub.s`, whose product is
    /// rounded first): the operands aligned with one guard bit
    /// ([`guard_align`]), then their sum, exact in `f64` (it spans at most
    /// 26 bits), truncated toward zero. 16770000 - 50.000004 is 16769950 here,
    /// where the exact difference chops to 16769949.
    #[must_use]
    pub fn add(a: f32, b: f32) -> f32 {
        let (a, b) = guard_align(a.to_bits(), b.to_bits());
        chop(f64::from(f32::from_bits(a)) + f64::from(f32::from_bits(b)))
    }

    /// The exact sum truncated toward zero, with no operand alignment: the
    /// port's model before the guard-bit evidence, kept for a VU0 lane model
    /// that wants it (the dumps test COP1 only). Knuth's 2Sum holds the exact
    /// sum as `hi + lo`; `lo` matters only when `hi` lands on an `f32`.
    #[must_use]
    pub fn add_unaligned(a: f32, b: f32) -> f32 {
        let (a64, b64) = (f64::from(a), f64::from(b));
        let hi = a64 + b64;
        let bb = hi - a64;
        let lo = (a64 - (hi - bb)) + (b64 - bb);
        let mut out = chop(hi);
        if f64::from(out) == hi && lo != 0.0 && (lo < 0.0) == (hi > 0.0) {
            out = toward_zero(out);
        }
        out
    }

    /// `sub.s`: `add(a, -b)`, which is what the R5900's subtract is.
    #[must_use]
    pub fn sub(a: f32, b: f32) -> f32 {
        add(a, -b)
    }

    /// `cvt.s.w`: the word, exact in `f64`, narrowed toward zero.
    #[must_use]
    pub fn cvt_s_w(value: i32) -> f32 {
        chop(f64::from(value))
    }

    /// One exact `f64` narrowed to `f32` toward zero.
    fn chop(exact: f64) -> f32 {
        let nearest = exact as f32;
        if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
            toward_zero(nearest)
        } else {
            nearest
        }
    }

    // The whole register domain (EE Core Users Manual, FPU chapter: number
    // formats and the O/U/D flags). The FPU has no Inf, NaN or denormal: an
    // exponent-0 pattern reads as signed zero, an exponent-255 pattern is the
    // ordinary magnitude 1.f x 2^128, a result past Fmax (0x7FFFFFFF) clamps
    // to +/-Fmax and one below 2^-126 flushes to signed zero. The helpers
    // above take IEEE-normal operands; the `*_register` ones take any pattern.

    /// An operand as the FPU reads it: an exponent-0 pattern is signed zero.
    #[must_use]
    pub fn operand(value: f32) -> f32 {
        if value.to_bits() & 0x7f80_0000 == 0 {
            f32::from_bits(value.to_bits() & 0x8000_0000)
        } else {
            value
        }
    }

    /// The exact value of a register pattern (`f64` holds 1.f x 2^128).
    fn register_value(value: f32) -> f64 {
        let bits = operand(value).to_bits();
        let exponent = (bits >> 23) & 0xff;
        let magnitude = if exponent == 0 {
            0.0
        } else {
            f64::from((bits & 0x7f_ffff) | 0x80_0000) * 2f64.powi(exponent as i32 - 150)
        };
        if bits & 0x8000_0000 == 0 {
            magnitude
        } else {
            -magnitude
        }
    }

    /// An exact value as a register pattern: truncated toward zero, +/-Fmax
    /// past exponent 255, signed zero below 2^-126.
    fn register_pattern(exact: f64) -> f32 {
        let sign = if exact.is_sign_negative() {
            0x8000_0000
        } else {
            0
        };
        let bits = exact.abs().to_bits();
        let exponent = (bits >> 52) as i64 - 1023 + 127;
        if exponent < 1 {
            return f32::from_bits(sign);
        }
        if exponent > 255 {
            return f32::from_bits(sign | 0x7fff_ffff);
        }
        f32::from_bits(sign | ((exponent as u32) << 23) | (((bits >> 29) as u32) & 0x7f_ffff))
    }

    /// `add.s` on register patterns: exponent-0 operands read as signed zero,
    /// then the guard-bit alignment of [`add`]; the aligned sum is exact in
    /// `f64` and stored as a pattern (chopped, +/-Fmax past exponent 255,
    /// flushed below 2^-126).
    #[must_use]
    pub fn add_register(a: f32, b: f32) -> f32 {
        let (a, b) = guard_align(operand(a).to_bits(), operand(b).to_bits());
        register_pattern(register_value(f32::from_bits(a)) + register_value(f32::from_bits(b)))
    }

    /// [`add_register`] without the operand alignment (exact sum, chopped):
    /// the earlier model, kept for VU0 lanes (see [`add_unaligned`]).
    #[must_use]
    pub fn add_register_unaligned(a: f32, b: f32) -> f32 {
        let (a, b) = (register_value(a), register_value(b));
        let hi = a + b;
        let bb = hi - a;
        let lo = (a - (hi - bb)) + (b - bb);
        let out = register_pattern(hi);
        if register_value(out) == hi && lo != 0.0 && (lo < 0.0) == (hi > 0.0) {
            operand(toward_zero(out))
        } else {
            out
        }
    }

    /// `mul.s` on register patterns: the product is exact in `f64`.
    #[must_use]
    pub fn mul_register(a: f32, b: f32) -> f32 {
        register_pattern(register_value(a) * register_value(b))
    }

    /// `div.s` on register patterns: the exact quotient rounded to nearest,
    /// ties to even (ee-division-rounding.md cases A/B). A zero divisor gives
    /// +/-Fmax by the sign product (D flag); a quotient past Fmax clamps to
    /// +/-Fmax and one below 2^-126 flushes to signed zero, as before.
    ///
    /// The truncated quotient `t` is exact (see [`div_register_truncated`]);
    /// the nearest one is `t` or the next pattern up, decided by the exact
    /// residual at their midpoint `m`: `|a| - m * |b|` is exact in `f64`
    /// (`m` has 25 bits, `b` 24, and the subtraction cancels).
    #[must_use]
    pub fn div_register(a: f32, b: f32) -> f32 {
        let truncated = div_register_truncated(a, b);
        if register_value(b) == 0.0 {
            return truncated;
        }
        let (a64, b64) = (register_value(a).abs(), register_value(b).abs());
        round_up_past_midpoint(truncated, |midpoint| a64 - midpoint * b64)
    }

    /// The exact quotient of register patterns truncated toward zero, the
    /// residual-corrected narrowing of [`div_truncated`]: VU0 VDIV as the
    /// port models it, and the divide inside `rsqrt.s` ([`rsqrt_register`]).
    /// A zero divisor gives +/-Fmax by the sign product.
    #[must_use]
    pub fn div_register_truncated(a: f32, b: f32) -> f32 {
        let (a64, b64) = (register_value(a), register_value(b));
        if b64 == 0.0 {
            return f32::from_bits(((a.to_bits() ^ b.to_bits()) & 0x8000_0000) | 0x7fff_ffff);
        }
        let out = register_pattern(a64 / b64);
        let quotient = register_value(out);
        let residual = a64 - quotient * b64;
        if quotient != 0.0
            && out.to_bits() & 0x7fff_ffff != 0x7fff_ffff
            && residual != 0.0
            && (residual < 0.0) != (a64 < 0.0)
        {
            operand(toward_zero(out))
        } else {
            out
        }
    }

    /// `sqrt.s`: the root of |x| (the EE takes the magnitude of a negative
    /// operand) rounded to nearest, ties to even. ee-division-rounding.md
    /// case C: ReadPad's radius `sqrt.s` at 2BE1A0 stored 0x42B3FFFF, the
    /// nearest root of 8099.998, where the truncated root is 0x42B3FFFE.
    /// A register root lies between 2^-63 and 2^65, so it is a normal word.
    #[must_use]
    pub fn sqrt_register(value: f32) -> f32 {
        let square = register_value(value).abs();
        let truncated = sqrt_register_truncated(value);
        // `m * m` is exact in `f64` (25-bit midpoint).
        round_up_past_midpoint(truncated, |midpoint| square - midpoint * midpoint)
    }

    /// The root of |x| truncated toward zero: VU0 VSQRT as the port models it
    /// (the dumps do not cover VU0), and the root inside `rsqrt.s`.
    #[must_use]
    pub fn sqrt_register_truncated(value: f32) -> f32 {
        let root = register_value(value).abs().sqrt();
        let nearest = root as f32;
        // The f64 root is far finer than an f32 step: it lands on an f32
        // only when that f32 is the exact root.
        if f64::from(nearest) > root {
            f32::from_bits(nearest.to_bits() - 1)
        } else {
            nearest
        }
    }

    /// `rsqrt.s fd, fs, ft`: `fs / sqrt(ft)` with both steps truncated. Its
    /// divide does not follow the `div.s` mode: ee-division-rounding.md case
    /// C (CRadiPad::ReadPad 2BDF90, `rsqrt.s(1, 8100)`) stored the truncated
    /// quotient 0x3C360B60 while `div.s` rounds to nearest in the same dumps.
    /// The root step is not discriminated by any dump (8100 is a square); it
    /// is truncated as PCSX2's chopped SQRTSS gives. A zero root gives
    /// +/-Fmax.
    #[must_use]
    pub fn rsqrt_register(a: f32, b: f32) -> f32 {
        div_register_truncated(a, sqrt_register_truncated(b))
    }

    /// Round-to-nearest from a truncated register result: `residual(m)` is
    /// the exact magnitude minus the midpoint `m` between `truncated` and the
    /// next pattern away from zero (positive when the exact value is past
    /// it). Zero (a flushed result) and +/-Fmax stay as they are.
    fn round_up_past_midpoint(truncated: f32, residual: impl Fn(f64) -> f64) -> f32 {
        let bits = truncated.to_bits();
        let magnitude = bits & 0x7fff_ffff;
        if magnitude == 0 || magnitude == 0x7fff_ffff {
            return truncated;
        }
        let low = register_value(f32::from_bits(magnitude));
        let high = register_value(f32::from_bits(magnitude + 1));
        let past = residual((low + high) * 0.5);
        if past > 0.0 || (past == 0.0 && magnitude & 1 == 1) {
            f32::from_bits((bits & 0x8000_0000) | (magnitude + 1))
        } else {
            truncated
        }
    }

    /// `cvt.w.s`: truncation toward zero. Past exponent 157 (|x| >= 2^31,
    /// exponent-255 patterns included) the word saturates to 0x7FFFFFFF or
    /// 0x80000000 by sign (EE Core Users Manual, CVT.W.S).
    #[must_use]
    pub fn cvt_w_s(value: f32) -> i32 {
        let bits = value.to_bits();
        if bits & 0x7f80_0000 <= 0x4e80_0000 {
            operand(value) as i32
        } else if bits & 0x8000_0000 == 0 {
            i32::MAX
        } else {
            i32::MIN
        }
    }
}

pub mod libm {
    use super::r5900;
    use crate::fall_control::ee;

    /// fdlibm's mask for the high part of a split float.
    fn high(value: f32) -> f32 {
        f32::from_bits(value.to_bits() & 0xffff_f000)
    }

    /// __ieee754_sqrtf 120250 as LIBM.A ships it: a zero or denormal word is
    /// returned as it is, a negative one is (x-x)/(x-x) (+Fmax on the EE), and
    /// any other word, exponent 255 included, takes the integer bit-by-bit
    /// root (120298..120314) rounded half-up on a non-zero remainder.
    #[must_use]
    pub fn sqrtf(x: f32) -> f32 {
        let hx = x.to_bits() as i32;
        if hx & 0x7fff_ffff <= 0x7f_ffff {
            return x;
        }
        if hx < 0 {
            let zero = ee::sub(x, x);
            return ee::div(zero, zero);
        }
        let mut m = (hx >> 23) - 0x7f;
        let mut ix = ((hx & 0x7f_ffff) | 0x80_0000) << (m & 1);
        m >>= 1;
        ix <<= 1;
        let (mut q, mut s, mut r) = (0i32, 0i32, 0x0100_0000i32);
        while r != 0 {
            let t = s + r;
            if t <= ix {
                s = t + r;
                ix -= t;
                q += r;
            }
            ix <<= 1;
            r >>= 1;
        }
        if ix != 0 {
            q += q & 1;
        }
        f32::from_bits(((q >> 1) + 0x3f00_0000 + (m << 23)) as u32)
    }

    /// The R(z) = p(z)/q(z) pair __ieee754_acosf 11E8F0 forms on all three
    /// arms (11E990..11EA80): p by mul.s/add.s from pS5 down, times z; q from
    /// qS4 down, plus 1.0.
    fn acos_ratio(z: f32) -> f32 {
        const P: [u32; 6] = [
            0x3811_ef08,
            0x3a4f_7f04,
            0xbd24_1146,
            0x3e4e_0aa8,
            0xbea6_b08f,
            0x3e2a_aaaa,
        ];
        const Q: [u32; 4] = [0x3d9d_c62d, 0xbf30_3360, 0x4001_572c, 0xc019_d138];
        let mut p = ee::mul(z, f32::from_bits(P[0]));
        for bits in &P[1..] {
            p = ee::mul(z, ee::add(p, f32::from_bits(*bits)));
        }
        let mut q = ee::mul(z, f32::from_bits(Q[0]));
        for bits in &Q[1..] {
            q = ee::mul(z, ee::add(q, f32::from_bits(*bits)));
        }
        ee::div(p, ee::add(q, 1.0))
    }

    /// __ieee754_acosf 11E8F0 as LIBM.A ships it (no NaN arm): |x| == 1 gives
    /// 0 or pi, |x| > 1 gives (x-x)/(x-x), |x| <= 2^-57 gives pi/2.
    #[must_use]
    pub fn acosf(x: f32) -> f32 {
        const PI: f32 = f32::from_bits(0x4049_0fda);
        const PIO2_HI: f32 = f32::from_bits(0x3fc9_0fda);
        const PIO2_LO: f32 = f32::from_bits(0x33a2_2168);
        let hx = x.to_bits() as i32;
        let ix = hx & 0x7fff_ffff;
        if ix == 0x3f80_0000 {
            return if hx > 0 { 0.0 } else { PI };
        }
        if ix > 0x3f80_0000 {
            let zero = ee::sub(x, x);
            return ee::div(zero, zero);
        }
        if ix < 0x3f00_0000 {
            if ix <= 0x2300_0000 {
                return PIO2_HI;
            }
            // 11E990..11EA94.
            let r = acos_ratio(ee::mul(x, x));
            return ee::sub(PIO2_HI, ee::sub(x, ee::sub(PIO2_LO, ee::mul(x, r))));
        }
        if hx < 0 {
            // 11EAA0..11EBC0.
            let z = ee::mul(ee::add(x, 1.0), 0.5);
            let s = sqrtf(z);
            let r = acos_ratio(z);
            let w = ee::add(s, ee::sub(ee::mul(r, s), PIO2_LO));
            return ee::sub(PI, ee::add(w, w));
        }
        // 11EBC8..11ECF8.
        let z = ee::mul(ee::sub(1.0, x), 0.5);
        let s = sqrtf(z);
        let df = high(s);
        let c = ee::div(ee::sub(z, ee::mul(df, df)), ee::add(s, df));
        let r = acos_ratio(z);
        let w = ee::add(df, ee::add(ee::mul(r, s), c));
        ee::add(w, w)
    }

    /// copysignf 108730: `magnitude` with the sign bit of `sign`.
    fn copysignf(magnitude: f32, sign: f32) -> f32 {
        f32::from_bits((magnitude.to_bits() & 0x7fff_ffff) | (sign.to_bits() & 0x8000_0000))
    }

    /// scalbnf 108770 as libg.a ships it: a zero or denormal word is returned,
    /// an exponent past 254 is copysign(huge, x) * huge, a non-positive one is
    /// the same overflow when n > 50000 and copysign(tiny, x) * tiny otherwise.
    fn scalbnf(x: f32, n: i32) -> f32 {
        const HUGE: f32 = f32::from_bits(0x7149_f2c9);
        const TINY: f32 = f32::from_bits(0x0da2_425f);
        let hx = x.to_bits();
        let ix = hx & 0x7fff_ffff;
        if ix <= 0x7f_ffff {
            return x;
        }
        let k = (ix >> 23) as i32 + n;
        if k >= 0x100 {
            return ee::mul(copysignf(HUGE, x), HUGE);
        }
        if k > 0 {
            return f32::from_bits((hx & 0x807f_ffff) | ((k as u32) << 23));
        }
        if n > 50_000 {
            ee::mul(copysignf(HUGE, x), HUGE)
        } else {
            ee::mul(copysignf(TINY, x), TINY)
        }
    }

    /// __ieee754_powf 11F6C0 as LIBM.A ships it, transcribed from the USA
    /// disassembly: no NaN/Inf arms (a zero or denormal y gives 1, a zero or
    /// denormal |x| takes the |x| == 1 arm), the |y| > 2^27 arm uses x - 1
    /// (not |x| - 1) at 11F910, and its saturations load 0x7F7FFFFF.
    #[must_use]
    pub fn powf(x: f32, y: f32) -> f32 {
        const BP: [f32; 2] = [1.0, 1.5];
        const DP_H: [u32; 2] = [0, 0x3f15_c000];
        const DP_L: [u32; 2] = [0, 0x35d1_cfdc];
        const HUGE: f32 = f32::from_bits(0x7149_f2c9);
        const TINY: f32 = f32::from_bits(0x0da2_425f);
        const SATURATED: f32 = f32::from_bits(0x7f7f_ffff);
        let c = f32::from_bits;
        let (hx, hy) = (x.to_bits() as i32, y.to_bits() as i32);
        let (ix, iy) = (hx & 0x7fff_ffff, hy & 0x7fff_ffff);
        if iy <= 0x7f_ffff {
            return 1.0;
        }
        // 11F71C..11F774: 0 not an integer, 1 odd, 2 even (negative x only).
        let mut yisint = 0;
        if hx < 0 {
            if iy > 0x4b7f_ffff {
                yisint = 2;
            } else if iy > 0x3f7f_ffff {
                let shift = 0x96 - (iy >> 23);
                let j = iy >> shift;
                if j << shift == iy {
                    yisint = 2 - (j & 1);
                }
            }
        }
        // 11F77C..11F7EC: y = +-1, 2, and 0.5 for x >= 0.
        if iy == 0x3f80_0000 {
            return if hy >= 0 { x } else { ee::div(1.0, x) };
        }
        if hy == 0x4000_0000 {
            return ee::mul(x, x);
        }
        if hy == 0x3f00_0000 && hx >= 0 {
            return sqrtf(x);
        }
        // fabsf 1213D0.
        let ax = f32::from_bits(ix as u32);
        if ix <= 0x7f_ffff || ix == 0x3f80_0000 {
            // 11F818..11F874.
            let mut z = ax;
            if hy < 0 {
                z = ee::div(1.0, z);
            }
            if hx < 0 {
                if (ix - 0x3f80_0000) | yisint == 0 {
                    let zero = ee::sub(z, z);
                    z = ee::div(zero, zero);
                } else if yisint == 1 {
                    z = ee::neg(z);
                }
            }
            return z;
        }
        let sign = ((hx as u32) >> 31) as i32;
        if (sign - 1) | yisint == 0 {
            let zero = ee::sub(x, x);
            return ee::div(zero, zero);
        }
        let (t1, t2);
        if iy > 0x4d00_0000 {
            // 11F8AC..11F8F8: |y| past 2^27.
            if ix <= 0x3f7f_fff7 {
                return if hy < 0 { SATURATED } else { 0.0 };
            }
            if ix > 0x3f80_0007 {
                return if hy > 0 { SATURATED } else { 0.0 };
            }
            // 11F900..11F994.
            let t = ee::sub(x, 1.0);
            let w = ee::mul(
                ee::mul(t, t),
                ee::sub(0.5, ee::mul(t, ee::sub(c(0x3eaa_aaaa), ee::mul(t, 0.25)))),
            );
            let u = ee::mul(t, c(0x3fb8_aa00));
            let v = ee::sub(ee::mul(t, c(0x36ec_a56f)), ee::mul(w, c(0x3fb8_aa3a)));
            t1 = high(ee::add(u, v));
            t2 = ee::sub(v, ee::sub(t1, u));
        } else {
            // 11F998..11F9D8: normalise |x| into [1, 2) or [0.75, 1.5).
            let j = ix & 0x7f_ffff;
            let mut n = (ix >> 23) - 0x7f;
            let mut ix = j | 0x3f80_0000;
            let mut k = 0usize;
            if j > 0x1c_c471 {
                if j > 0x5d_b3d6 {
                    n += 1;
                    ix -= 0x80_0000;
                } else {
                    k = 1;
                }
            }
            // 11F9DC..11FB28: s = (ax - bp) / (ax + bp) and log2 of it.
            let ax = f32::from_bits(ix as u32);
            let u = ee::sub(ax, BP[k]);
            let v = ee::div(1.0, ee::add(ax, BP[k]));
            let s = ee::mul(u, v);
            let s_h = high(s);
            let t_h = f32::from_bits(
                ((((ix >> 1) | 0x2000_0000) + ((k as i32) << 21)) + 0x4_0000) as u32,
            );
            let t_l = ee::sub(ax, ee::sub(t_h, BP[k]));
            let s_l = ee::mul(v, ee::sub(ee::sub(u, ee::mul(s_h, t_h)), ee::mul(s_h, t_l)));
            let s2 = ee::mul(s, s);
            let mut r = ee::mul(s2, c(0x3e53_f142));
            for bits in [0x3e6c_3254, 0x3e8b_a304, 0x3eaa_aaab, 0x3edb_6db7] {
                r = ee::mul(s2, ee::add(r, c(bits)));
            }
            r = ee::mul(ee::mul(s2, s2), ee::add(r, c(0x3f19_9999)));
            r = ee::add(r, ee::mul(s_l, ee::add(s_h, s)));
            let s2 = ee::mul(s_h, s_h);
            let t_h = high(ee::add(ee::add(s2, 3.0), r));
            let t_l = ee::sub(r, ee::sub(ee::sub(t_h, 3.0), s2));
            let u = ee::mul(s_h, t_h);
            let v = ee::add(ee::mul(s_l, t_h), ee::mul(t_l, s));
            let p_h = high(ee::add(u, v));
            let p_l = ee::sub(v, ee::sub(p_h, u));
            // 11FB40..11FBC8: 2/(3 ln 2) * (s + ...), plus dp_h, dp_l and n.
            let z_h = ee::mul(p_h, c(0x3f76_3800));
            let z_l = ee::add(
                ee::add(ee::mul(p_h, c(0x369d_c39f)), ee::mul(p_l, c(0x3f76_384e))),
                c(DP_L[k]),
            );
            let t = ee::cvt_s_w(n);
            t1 = high(ee::add(ee::add(ee::add(z_h, z_l), c(DP_H[k])), t));
            t2 = ee::sub(z_l, ee::sub(ee::sub(ee::sub(t1, t), c(DP_H[k])), z_h));
        }
        // 11FBCC..11FC1C: (-1)**odd for a negative x, y split as y1 + (y - y1).
        let s = if (sign - 1) | (yisint - 1) == 0 {
            -1.0
        } else {
            1.0
        };
        let y1 = high(y);
        let p_l = ee::add(ee::mul(ee::sub(y, y1), t1), ee::mul(y, t2));
        let mut p_h = ee::mul(y1, t1);
        let z = ee::add(p_l, p_h);
        let j = z.to_bits() as i32;
        let i = j & 0x7fff_ffff;
        if j > 0 {
            if i > 0x4301_0000
                || (i == 0x4301_0000 && ee::lt(ee::sub(z, p_h), ee::add(p_l, c(0x3338_aa3b))))
            {
                return ee::mul(ee::mul(s, HUGE), HUGE);
            }
        } else if i > 0x42fc_0000 || (i == 0x42fc_0000 && ee::le(p_l, ee::sub(z, p_h))) {
            return ee::mul(ee::mul(s, TINY), TINY);
        }
        // 11FCE4..11FD4C: n = [z + 0.5] off the exponent bits.
        let mut n = 0;
        let mut z_bits = z.to_bits();
        if i > 0x3f00_0000 {
            let m = (j + (0x80_0000 >> ((i >> 23) - 0x7e))) as u32;
            let k = ((m >> 23) & 0xff) as i32 - 0x7f;
            let t = f32::from_bits(m & !(0x7f_ffffu32 >> k));
            n = (((m & 0x7f_ffff) | 0x80_0000) >> (23 - k)) as i32;
            if j < 0 {
                n = -n;
            }
            p_h = ee::sub(p_h, t);
            z_bits = ee::add(p_l, p_h).to_bits();
        }
        // 11FD50..11FE44: exp of the remainder.
        let t = f32::from_bits(z_bits & 0xffff_f000);
        let u = ee::mul(t, c(0x3f31_7200));
        let v = ee::add(
            ee::mul(ee::sub(p_l, ee::sub(t, p_h)), c(0x3f31_7217)),
            ee::mul(t, c(0x35bf_be8c)),
        );
        let z = ee::add(u, v);
        let w = ee::sub(v, ee::sub(z, u));
        let t = ee::mul(z, z);
        let mut p = ee::mul(t, c(0x3331_bb4b));
        for bits in [0xb5dd_ea0e, 0x388a_b354, 0xbb36_0b60] {
            p = ee::mul(t, ee::add(p, c(bits)));
        }
        let t1 = ee::sub(z, ee::mul(t, ee::add(p, c(0x3e2a_aaaa))));
        let r = ee::sub(
            ee::div(ee::mul(z, t1), ee::sub(t1, 2.0)),
            ee::add(w, ee::mul(z, w)),
        );
        let z = ee::sub(1.0, ee::sub(r, z));
        // 11FE48..11FE74: add n to the exponent, through scalbnf 108770 when
        // that leaves it non-positive.
        let j = (z.to_bits() as i32).wrapping_add(n << 23);
        let z = if j >> 23 > 0 {
            f32::from_bits(j as u32)
        } else {
            scalbnf(z, n)
        };
        ee::mul(s, z)
    }

    const T: [f32; 13] = [
        f32::from_bits(0x3eaa_aaab),
        f32::from_bits(0x3e08_8889),
        f32::from_bits(0x3d5d_0dd1),
        f32::from_bits(0x3cb3_27a3),
        f32::from_bits(0x3c11_371e),
        f32::from_bits(0x3b6b_6916),
        f32::from_bits(0x3abe_de47),
        f32::from_bits(0x3a1a_26c7),
        f32::from_bits(0x3981_37b8),
        f32::from_bits(0x38a3_f445),
        f32::from_bits(0x3895_c07a),
        f32::from_bits(0xb79b_ae5e),
        f32::from_bits(0x37d9_5384),
    ];

    const PIO4: f32 = f32::from_bits(0x3f49_0fda);

    const PIO4LO: f32 = f32::from_bits(0x3322_2167);

    const SPLIT: u32 = 0x3f2c_a13f;

    const TINY: u32 = 0x3180_0000;

    #[must_use]
    pub fn tanf(x: f32) -> f32 {
        if !x.is_finite() || (x.to_bits() & 0x7fff_ffff) > PIO4.to_bits() {
            return x.tan();
        }
        kernel_tanf(x)
    }

    fn kernel_tanf(x: f32) -> f32 {
        let hx = x.to_bits();
        let ix = hx & 0x7fff_ffff;

        if ix < TINY && x as i32 == 0 {
            return x;
        }
        let large = ix > SPLIT;

        let mut xx = x;
        if large {
            if hx & 0x8000_0000 != 0 {
                xx = -xx;
            }
            xx = r5900::add(r5900::sub(PIO4, xx), PIO4LO);
        }

        let z = r5900::mul(xx, xx);
        let w = r5900::mul(z, z);
        let s = r5900::mul(z, xx);

        let t0s = r5900::mul(T[0], s);

        let mut even = r5900::add(T[10], r5900::mul(w, T[12]));
        let mut odd = r5900::add(T[9], r5900::mul(w, T[11]));
        even = r5900::add(T[8], r5900::mul(w, even));
        odd = r5900::add(T[7], r5900::mul(w, odd));
        even = r5900::add(T[6], r5900::mul(w, even));
        odd = r5900::add(T[5], r5900::mul(w, odd));
        even = r5900::add(T[4], r5900::mul(w, even));
        odd = r5900::add(T[3], r5900::mul(w, odd));
        let inner = r5900::add(T[2], r5900::mul(w, even));
        let r0 = r5900::add(T[1], r5900::mul(w, odd));

        let v = r5900::mul(z, inner);
        let mut r = r5900::mul(s, r5900::add(r0, v));
        r = r5900::add(r, 0.0);
        r = r5900::mul(z, r);
        r = r5900::add(0.0, r);
        r = r5900::add(r, t0s);

        let sum = r5900::add(xx, r);
        if !large {
            return sum;
        }

        let sign = if (hx as i32 >> 30) & 2 != 0 {
            -1.0
        } else {
            1.0
        };
        let quotient = r5900::div(r5900::mul(sum, sum), r5900::add(sum, 1.0));
        let folded = r5900::sub(xx, r5900::sub(quotient, r));
        r5900::mul(sign, r5900::sub(1.0, r5900::add(folded, folded)))
    }
}

#[must_use]
pub fn system_aspect(width: i16, height: i16) -> f32 {
    r5900::div(
        r5900::mul(
            ASPECT_FOUR_THIRDS,
            r5900::mul(SCAN_CORRECTION, f32::from(height)),
        ),
        f32::from(width),
    )
}

#[must_use]
pub fn widescreen_half_angle(half: f32) -> f32 {
    r5900::div(r5900::mul(WIDESCREEN_ANGLE_GAIN, half), ASPECT_FOUR_THIRDS)
}

#[must_use]
pub fn widescreen_aspect(aspect: f32) -> f32 {
    r5900::mul(aspect, WIDESCREEN_ASPECT_GAIN)
}

pub const WIDESCREEN_ZOOM_BASE: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DisplayMode {
    #[default]
    FourThree,
    SixteenNine,
}

pub const CONFIG_BLOCK_POINTER: u32 = 0x003B_2664;

pub const WIDESCREEN_CONFIG_BIT: u8 = 0x02;

pub const OVERLAY_WIDE_SCALE: f32 = f32::from_bits(0x3f3f_d9a1);

pub const OVERLAY_WIDE_ATTRIBUTE: u32 = 0x0800_0000;

impl DisplayMode {
    #[must_use]
    pub fn from_config_byte(byte: u8) -> Self {
        if byte & WIDESCREEN_CONFIG_BIT != 0 {
            Self::SixteenNine
        } else {
            Self::FourThree
        }
    }

    #[must_use]
    pub fn config_byte(self, base: u8) -> u8 {
        (base & !WIDESCREEN_CONFIG_BIT)
            | if self == Self::SixteenNine {
                WIDESCREEN_CONFIG_BIT
            } else {
                0
            }
    }

    #[must_use]
    pub fn overlay_horizontal_scale(self) -> f32 {
        match self {
            Self::FourThree => 1.0,
            Self::SixteenNine => OVERLAY_WIDE_SCALE,
        }
    }

    #[must_use]
    pub fn overlay_attribute(self, base: u32) -> u32 {
        match self {
            Self::FourThree => base,
            Self::SixteenNine => base | OVERLAY_WIDE_ATTRIBUTE,
        }
    }
}

// ---------------------------------------------------------------------------
// Per-tick input and output
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PosePair {
    pub camera: [f32; 3],
    pub target: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TickInput {
    pub sync_count: f32,

    pub screen: [i16; 2],
    pub display_mode: DisplayMode,

    pub capture_source: Option<CapturedObject>,
    /// Mode 3.
    pub rail: Option<PosePair>,
    /// Mode 2. `None` while the background SAF owner cannot answer.
    pub animation: Option<AnimationObjects>,
    /// BackGroundProcess's SetValues (2721F8) on the scene nodes at +0x14
    /// and +0x10, at the map frame of a Run whose map clock ran (bg+6 bit
    /// 0x1000, bg+9 clear, 272140..272154): every entry of a track without
    /// the script-only flag (SetValues 2201BC), once-only ones skipped.
    /// `None` when it did not run or the objects are the system's own.
    pub background: Option<AnimationObjects>,
}

/// CameraProcess_Animation's SetOneValue per slot (0 the target object
/// +0x14, 1 the camera +0x10): what the background SAF entries bound to the
/// object store at that slot's frame. The default stores nothing and returns
/// 0, as for an object no entry is bound to.
pub type AnimationObjects = [AnimationValues; 2];

/// The background SAF controller's own fields SetValue 2203F0 stores into.
/// It is gpBackGround+0x10, a CSafController2 that AttachData_Main takes
/// from operator new (275A0C; MallocHigh 12C050 clears nothing) and whose
/// constructor 22BF90 leaves +0x20..+0x2C and +0x4C alone, so `None` is heap
/// no store has written yet. Every entry of the controller shares them.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SafControllerFields {
    /// +0x20..+0x28: the Euler lanes types 12/13 store (220900/220990),
    /// which MaxEuler 1EA670 reads whole once lane 2 is stored.
    pub euler_20: [Option<f32>; 3],
    /// +0x4C: types 19-21 (220BB8, 220C14, 220C6C) and Euler lane 11; type
    /// 27 hands it to CLookAtController::GetValue as the roll (220ED4).
    pub roll_4c: Option<f32>,
}

impl SafControllerFields {
    /// MaxEuler's input when lane 2 is stored (22092C/2209BC): the three
    /// lanes as they stand. `Err` when one is heap no store has written.
    pub fn euler_input(&self) -> Result<[f32; 3], &'static str> {
        match self.euler_20 {
            [Some(x), Some(y), Some(z)] => Ok([x, y, z]),
            _ => Err(
                "converts the controller's +0x20 Euler scratch while one of its lanes is still the uninitialised heap operator new 275A0C left (no type 12/13 store has written it)",
            ),
        }
    }

    pub(crate) fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for lane in self.euler_20.into_iter().chain([self.roll_4c]) {
            word(u32::from(lane.is_some()));
            word(lane.map_or(0, f32::to_bits));
        }
    }
}

/// What SetValue types 82-88 store into gpCameraManager+0x94's fog
/// (221B58..2220CC; nothing while +0x94 is 0): FOGCOL +0x540 bytes, and the
/// far +0x550 / near +0x554 rates SetFogFarRate 1B46E0 / SetFogNearRate
/// 1B4690 store before rebuilding +0x548/+0x54C from all the fog fields.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FogFieldStores {
    /// R, G, B of FOGCOL. Every store also clears the top byte (221C50,
    /// 221D40, 221D68, 221D90), which the port's words never carry.
    pub colour_540: [Option<u8>; 3],
    pub far_rate_550: Option<f32>,
    pub near_rate_554: Option<f32>,
}

impl FogFieldStores {
    /// `later` over `self`, field by field.
    pub fn merge(&mut self, later: Self) {
        for (slot, byte) in self.colour_540.iter_mut().zip(later.colour_540) {
            if byte.is_some() {
                *slot = byte;
            }
        }
        if later.far_rate_550.is_some() {
            self.far_rate_550 = later.far_rate_550;
        }
        if later.near_rate_554.is_some() {
            self.near_rate_554 = later.near_rate_554;
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// FOGCOL `word` with the stored bytes in place.
    #[must_use]
    pub fn colour_word(&self, word: u32) -> u32 {
        let mut word = word & 0x00ff_ffff;
        for (lane, byte) in self.colour_540.into_iter().enumerate() {
            if let Some(byte) = byte {
                word = (word & !(0xff << (8 * lane))) | (u32::from(byte) << (8 * lane));
            }
        }
        word
    }

    pub(crate) fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for byte in self.colour_540 {
            word(byte.map_or(0x100, u32::from));
        }
        for rate in [self.far_rate_550, self.near_rate_554] {
            word(u32::from(rate.is_some()));
            word(rate.map_or(0, f32::to_bits));
        }
    }
}

/// The active camera's fog stores, split by where they fall against
/// SetWldFog 27A520, which CameraProcess runs (279128) after
/// CameraProcess_Animation's SetOneValue and before CRadiSceneAfter's
/// BackGroundProcess (2C4C6C), and SelectCamera runs (27A360) after its own
/// SetOneValue. SetWldFog rewrites FOGCOL when the map has a FogColor
/// controller (gpBackGround+0x14D4) or a fog colour animation (+0x2C0) and
/// each rate when the map has that controller (+0x14D8 near, +0x14DC far),
/// so a store it has since followed stands only for a field it does not
/// write.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CameraFogStores {
    /// Stores this Run's SetWldFog came after: SetOneValue ones, and every
    /// store of an earlier Run.
    pub before_wld_fog: FogFieldStores,
    /// BackGroundProcess's SetValues stores of this Run.
    pub after_wld_fog: FogFieldStores,
}

impl CameraFogStores {
    /// A new Run: last Run's late stores now precede this Run's SetWldFog.
    pub fn begin_run(&mut self) {
        let after = std::mem::take(&mut self.after_wld_fog);
        self.before_wld_fog.merge(after);
    }

    /// What stands over the fields SetWldFog last wrote, given which of
    /// FOGCOL, the near rate and the far rate it has a writer for.
    #[must_use]
    pub fn standing(&self, colour: bool, near: bool, far: bool) -> FogFieldStores {
        let mut standing = self.before_wld_fog;
        if colour {
            standing.colour_540 = [None; 3];
        }
        if near {
            standing.near_rate_554 = None;
        }
        if far {
            standing.far_rate_550 = None;
        }
        standing.merge(self.after_wld_fog);
        standing
    }

    pub(crate) fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        self.before_wld_fog.fold_digest(word);
        self.after_wld_fog.fold_digest(word);
    }
}

/// SetValue types 82-84's byte: below 0 is 0, anything not at most 1.0 is
/// 1.0 (221B70..221C14, 221CD8..221D04), then `mul.s` by 255.0 and
/// `cvt.w.s`, both toward zero, which the exact product's truncation is.
fn fog_colour_byte(value: f32) -> u8 {
    let value = if value < 0.0 {
        0.0
    } else if value <= 1.0 {
        value
    } else {
        1.0
    };
    (f64::from(value) * 255.0) as u8
}

/// CSafController::SetOneValue (USA 220290) on one object. Each field is
/// `None` unless an applied entry's SetValue (2203F0) case stored it. The
/// provider folds the entries in list order with [`AnimationValues::store`],
/// so a later store replaces an earlier one lane by lane.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimationValues {
    /// Types 0-2: SetPosition (1AD890), object +0x20.
    pub position: Option<[f32; 3]>,
    /// Lanes stored while no whole position was: types 10/11 (220810/
    /// 220888) put one lane into a copy of +0x20 and SetPosition it, 279/280
    /// (227DA0/227DF8) store +0x20 itself.
    pub position_lanes: [Option<f32>; 3],
    /// Types 3-6, 309, 336: SetPosture (1AD8F0/1AD910), the raw +0x30
    /// quaternion; CreateTree's camera remap (23BD74) happens at load only.
    pub posture: Option<[f32; 4]>,
    /// Types 7-9: SetScale (1AD9F0) after a w of 1.0; 307/308 (2287D0/
    /// 228830) store the quad at +0x40 without it.
    pub scale: Option<[f32; 3]>,
    /// Types 14/15 (220A20/220A98): one lane of a copy of +0x40, SetScale.
    pub scale_lanes: [Option<f32>; 3],
    /// CCamera +0x214: types 16-18 (220AD0..220B9C), 193/194, 285/286,
    /// 289/290, 314-317, 322/323.
    pub roll_214: Option<f32>,
    /// CCamera +0x244: types 320/321 (228CA0/228CF8).
    pub distance_244: Option<f32>,
    /// CCamera +0x250 and +0x254: types 139/140 (224660/2246C0), which also
    /// store +0x258 that CalcSystemCameraZoom 27A3F0 rewrites before use.
    pub field_250: Option<f32>,
    pub scale_254: Option<f32>,
    /// CCamera +0x260: types 45-47 (2220D8..2221A4).
    pub angle_260: Option<f32>,
    /// CCamera +0x274: types 293/294 (2282A0/2282F8).
    pub field_274: Option<f32>,
    /// CCamera +0x290..+0x29C: types 177/178 store x, y, z with the current
    /// w (225420/225488), 179/180 the w (2254F0/225548).
    pub viewport_290: [Option<f32>; 4],
    /// CCamera +0x2A0..+0x2AC: types 181/182 x, y, z (2255A0/225608),
    /// 215/216 x (226250/2262A8), 183/184 w (225670/2256C8).
    pub viewport_2a0: [Option<f32>; 4],
    /// CCamera +0x3F0: types 93/94 (223580/2235D8).
    pub shake_3f0: Option<f32>,
    /// The background SAF controller's own fields once this call is done.
    /// The provider starts the fold from their state before it.
    pub controller: SafControllerFields,
    /// gpLightManager +0x310..+0x31C, another live object: type 79's three
    /// lanes (2219A0..221A04) and types 80/81's one (221A58/221AD8), each
    /// clamped below at 0.
    pub ambient_310: [Option<f32>; 4],
    /// gpCameraManager+0x94's fog fields, types 82-88.
    pub fog: FogFieldStores,
    /// Type 25's or 26's +0x208 parent: the background node of that name.
    pub parent_208: Option<[u8; 16]>,
    /// gpLightManager +0x370/+0x380, the hemisphere colours types 332/333
    /// and 334/335 store (228F10, 228FF0) before CalcHemisphereCoefficient
    /// 1E4840 rebuilds +0x390..+0x3A8 from their x, y and z.
    pub hemisphere_370: Option<[f32; 3]>,
    pub hemisphere_380: Option<[f32; 3]>,
    /// CCamera +0x284/+0x288, the screen centre MakeCameraMatrix's
    /// ScreenMatrix and ClipToScreenMatrix take less +0x3F0/+0x3F4 (1B5084,
    /// 1B51A4): types 157/158 y/z (224D40), 221/222 (2264C0), 223/224
    /// (2265C0), 237/238 (226DB8).
    pub centre_284: Option<f32>,
    pub centre_288: Option<f32>,
    /// CCamera +0x3CC/+0x3D0, words MakeCameraMatrix converts with
    /// `cvt.s.w` (1B506C, 1B5080): types 167/168 and 271/272 store a float's
    /// bits there.
    pub depth_3cc: Option<u32>,
    pub depth_3d0: Option<u32>,
    /// Packed-colour stores over +0x290 (types 229-232, 226964/226AA4) and
    /// +0x298 (241-244, 227094/2271D4) while no whole value was stored:
    /// `[keep, bits]`, the field's bits ANDed with `keep`, ORed with `bits`.
    pub viewport_290_packed: [Option<[u32; 2]>; 4],
    /// CCameraManager::Run's inputs on the active camera: +0x3C8 (types
    /// 165/166), the +0x3D4 word (273/274).
    pub dof_3c8: Option<f32>,
    pub word_3d4: Option<u32>,
    /// Bytes +0x3D8..+0x3DF as a float store at +0x3D8 (275/276) or +0x3DC
    /// (277/278) lays them down: +0x3DD is the near-plane flag and +0x3DE
    /// the distance tracking the lens carries.
    pub bytes_3d8: [Option<u8>; 8],
    /// The return: the largest GetLoopCount of the entries whose case keeps
    /// it (2204C0..2204D4 and siblings), from 0.
    pub loop_count: i32,
}

/// One SetValue (USA 2203F0) case on a camera-system object, by what it
/// stores. Every case jumps through table 370C70 on the entry's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SetValueStore {
    /// Types 28/29 jump straight to the exit 2290C8; types 30-36 and 65-78
    /// store through the entry's +0x0C object, which CreateControllers
    /// zeroes (22B194) for every entry whose +0x0D is not 2.
    Nothing,
    /// [`SetValueStore::Nothing`] after a vector GetValue (types 69/70).
    NothingVector,
    /// [`SetValueStore::Nothing`] before any GetValue (types 36, 68, 72, 73
    /// test +0x0C first), so it takes no sample and keeps no loop count.
    NothingUnsampled,
    Position,
    PositionLane,
    PositionX,
    Posture,
    Scale,
    ScaleLane,
    Roll214,
    Distance244,
    Lens250,
    Angle260,
    Field274,
    Viewport290Xyz,
    Viewport290W,
    Viewport2a0Xyz,
    Viewport2a0X,
    Viewport2a0W,
    /// Types 155/156 (224C30/224C88) store CCamera +0x27C, which
    /// CalcSystemCameraZoom 27A3F0 rewrites in the same CameraProcess
    /// (279058) before any reader.
    Ratio27c,
    Shake3f0,
    /// Types 59-61 (222578..222640) and 295/296 (228350/2283A8) store CCamera
    /// +0x278, and 59-61 then run CLight::CalcSpotCoefficient 1DCF00 (no
    /// CCamera override; it only writes +0x26C/+0x270, which CCamera's code
    /// never reads). MakeCameraMatrix rewrites +0x278 (1B5024) in CCamera::Run
    /// before PrepareCameraForRendering and the frustum readers use it.
    Projector278,
    /// Types 12/13 (220900..22094C): one lane of the controller's +0x20
    /// scratch; storing lane 2 then sets the object's posture from MaxEuler
    /// 1EA670 of all three (vtable +0x34, SetPosture 1AD910), which the
    /// provider stores as [`SetValueStore::Posture`].
    EulerLane,
    /// Types 19-21: the controller's own +0x4C.
    ControllerRoll4c,
    /// Types 22-24: CHierarchicalObject::SetVisibility 1CE870, which neither
    /// CCamera nor a null node overrides. It writes +0x200 and the +0x6C 0x40
    /// gate bit; CCamera::Run 1B4550, MakeCameraMatrix 1B4E20 and a null
    /// node's MakeMatrix read neither, and the node's children inherit it
    /// through the map tree the background renderer poses.
    Visibility,
    /// Type 79: gpLightManager +0x310..+0x318.
    Ambient310,
    /// Types 80/81: one lane of gpLightManager's +0x310 quad.
    Ambient310Lane,
    /// Type 82: the active camera's FOGCOL (221B58..221C64).
    FogColour540,
    /// Types 83/84: one FOGCOL byte (221CB8..221DAC); a lane past blue
    /// stores nothing (221D30).
    FogColour540Lane,
    /// Types 85/86: SetFogFarRate 1B46E0 on the active camera.
    FogFarRate550,
    /// Types 87/88: SetFogNearRate 1B4690 on the active camera.
    FogNearRate554,
    /// Type 25 (220D68..220D88): a nonzero name-controller object becomes
    /// the object's +0x208 hierarchy parent, which MakeMatrix multiplies by
    /// its +0xD0 (1CEAF0).
    Parent208,
    /// Type 26 (220D90..220E1C): [`SetValueStore::Parent208`] from this
    /// frame's object, after setting the controller's +0x60 to this object
    /// when its +0x208 is not the object one frame later (220E00..220E0C).
    /// SetValues then samples this object's later entries of the pass at
    /// the truncated frame (2201D8..2201F4); [`SetValuesMark`] keeps that.
    Parent208Marked,
    /// Types 332/333 and 334/335: gpLightManager's +0x370 / +0x380
    /// hemisphere colour quad.
    Hemisphere370,
    Hemisphere380,
    /// CCamera fields CCamera::Run rewrites before any reader: the
    /// InverseRotateMatrix rows +0x2C0..+0x2FF (1B4F98..1B4FB0), ScreenMatrix
    /// +0x300..+0x33F (1B5050), ClipMatrix +0x340..+0x37F (1B50FC), +0x3C4
    /// (1B516C) and the transposed +0x380..+0x3BF (1B51C4..1B51D8), all in
    /// MakeCameraMatrix. A scalar case, then a quad one.
    MatrixRewritten,
    MatrixRewrittenVector,
    /// A field of another class (CParticleEmitter, CLight, CProjector) that
    /// no CCamera, CCameraManager or CRadiCameraSystem code reads on a
    /// camera: +0x240, +0x248, +0x28C, +0x2B0..+0x2BC, +0x3EC, +0x3F8,
    /// +0x3FC, +0x43C, +0x440, +0x494..+0x496. A scalar case, then a quad.
    NotCameraField,
    NotCameraFieldVector,
    /// Types 135/136 (224538): the +0x250 quad, of which the lens carries
    /// x (+0x250) and y (+0x254); CalcSystemCameraZoom rewrites +0x258.
    Lens250Quad,
    /// Types 137/138 (2245F8), 213/214 (2261E8) and 233/234 (226B98): the
    /// +0x260 quad or three floats, of which only x, the field of view, has
    /// a CCamera reader.
    Angle260Quad,
    /// Types 153/154 (224BC0) and 235/236 (226CB0): +0x270..+0x27C, of which
    /// the lens carries y (+0x274); +0x278 is rewritten and +0x27C kept.
    Field274Quad,
    /// Types 209/210 (226068): the +0x240 quad, of which only y (+0x244)
    /// has a CCamera reader.
    Distance244Quad,
    /// Types 157/158 (224D40): +0x280..+0x28C, of which y and z are the
    /// screen centre; PrepareCameraForRendering rewrites +0x280 (1B4BC0).
    Centre280Quad,
    /// Types 221/222: +0x284.
    Centre284,
    /// Types 223/224: +0x288 (and +0x248, which no camera code reads).
    Centre288,
    /// Types 237/238 (226DB8/226DBC): +0x288 = -v and +0x290 = 2v.
    SpotWidth290,
    /// Types 239/240 (226F00): +0x294 = 2v (and -v at +0x28C).
    SpotHeight294,
    /// Types 229/230 and 241/242: R, G, B times 128 packed under the top
    /// byte of +0x290 / +0x298; 231/232 and 243/244 the alpha into it.
    PackedColour290,
    PackedAlpha290,
    PackedColour298,
    PackedAlpha298,
    /// Types 167/168 / 271/272: a float's bits in the +0x3CC / +0x3D0 word.
    Depth3cc,
    Depth3d0,
    /// Types 165/166: +0x3C8; 273/274: a float's bits in the +0x3D4 word.
    Dof3c8,
    Word3d4,
    /// Types 275/276 / 277/278: a float's four bytes at +0x3D8 / +0x3DC.
    Bytes3d8,
    Bytes3dc,
}

/// The sample one [`SetValueStore`] takes from the entry's controller.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SetValueSample {
    None,
    Scalar(f32),
    Vector([f32; 3]),
    Quaternion([f32; 4]),
    /// A name controller's GetValue: the object CreateControllers bound by
    /// that name (SearchName), `None` when the tree has none.
    Node(Option<[u8; 16]>),
    /// Type 26's two name-controller GetValues: at the frame (220D9C) and
    /// one frame later (`add.s` 1.0, 220DBC).
    NodeFrames {
        now: Option<[u8; 16]>,
        next: Option<[u8; 16]>,
    },
}

/// An object's +0x208 as SetValue type 26 compares it with the name
/// controller's object one frame later (220E00..220E04).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ObjectParent {
    /// 0: SelectCamera / SetCameraTarget cleared it (27A1E8, 27A0EC), or a
    /// tree root SetStandardParameter left none (2328B8).
    #[default]
    None,
    /// The first background node of this name (SearchName 239960).
    Node([u8; 16]),
    /// A scene node the camera system selected, by the name SearchCamera /
    /// GetCameraTargetObject builds for it (27A7B8..27A824).
    Scene(crate::world::camera::SceneCameraName),
    /// Another object, which no name controller of the tree answers.
    Object,
}

/// One SetValues pass's controller +0x60 (2201D8..2201F4): 0 at the pass's
/// start (220148), an object once a type 26 entry marks it (220E0C). An
/// entry whose object is the mark (an objectless 0xE0..0xEF entry while it
/// is 0, too) is sampled at the pass's frame through `cvt.w.s` and back
/// (220174, 2201F4); any other entry clears it (220210) and takes the frame.
/// SetOneValue (220290) never reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SetValuesMark(Option<[u8; 16]>);

impl SetValuesMark {
    /// The frame the entry of `object` (`None`: no object) is sampled at.
    pub fn entry_frame(&mut self, object: Option<[u8; 16]>, frame: f32) -> f32 {
        if self.0 == object {
            r5900::cvt_s_w(r5900::cvt_w_s(frame))
        } else {
            self.0 = None;
            frame
        }
    }

    /// Type 26 on `object` (220E00..220E0C): marked when its +0x208 is not
    /// the name controller's object one frame later.
    pub fn store_type_26(
        &mut self,
        object: [u8; 16],
        parent_208: ObjectParent,
        next: Option<[u8; 16]>,
    ) {
        if parent_208 != next.map_or(ObjectParent::None, ObjectParent::Node) {
            self.0 = Some(object);
        }
    }
}

/// How SetValue 2203F0 treats `type_id` on CameraProcess_Animation's
/// target (+0x14) or camera (+0x10) object, and whether the case keeps
/// GetLoopCount (the first case of each family does not). `Err` names the
/// native reason the store has no port.
pub fn set_value_store(
    type_id: i16,
    target: bool,
    parameter_kind: u8,
) -> Result<(SetValueStore, bool), &'static str> {
    use SetValueStore as S;
    let first = matches!(
        type_id,
        0 | 3
            | 7
            | 16
            | 19
            | 22
            | 25
            | 30
            | 33
            | 36
            | 37
            | 42
            | 45
            | 48
            | 51
            | 56
            | 59
            | 62
            | 65
            | 68
            | 73
            | 76
    );
    let store = match type_id {
        // 2203F0..220454: types past 0x150 skip the switch.
        ..=-1 | 0x151.. => S::Nothing,
        0..=2 => S::Position,
        3..=6 | 309 | 336 => S::Posture,
        7..=9 => S::Scale,
        10 | 11 => S::PositionLane,
        14 | 15 => S::ScaleLane,
        28 | 29 => S::Nothing,
        // Types 30-36 and 65-78 store through the entry's +0x0C object, which
        // CreateControllers zeroes (22B194) for an entry whose +0x0D is not
        // 2: 36, 68, 72 and 73 test it before GetValue (221340, 222A30,
        // 222E68, 222F90), 69/70 after a vector GetValue (222B14, 222C2C),
        // the rest after a scalar one.
        36 | 68 | 72 | 73 if parameter_kind != 2 => S::NothingUnsampled,
        69 | 70 if parameter_kind != 2 => S::NothingVector,
        30..=35 | 65..=67 | 71 | 74..=78 if parameter_kind != 2 => S::Nothing,
        // The camera's own Run sets the +0x50 rebuild flag every frame
        // (CCamera::Run 1B456C); a target's MakeMatrix skips without it
        // (1CEB58), and the port keeps no rebuild flag for it.
        279 | 280 if !target => S::PositionX,
        307 | 308 if !target => S::Scale,
        // The controller's own fields and the stores into other live
        // objects land the same for a camera and a target.
        12 | 13 => S::EulerLane,
        19..=21 => S::ControllerRoll4c,
        22..=24 => S::Visibility,
        79 => S::Ambient310,
        80 | 81 => S::Ambient310Lane,
        82 => S::FogColour540,
        83 | 84 => S::FogColour540Lane,
        85 | 86 => S::FogFarRate550,
        87 | 88 => S::FogNearRate554,
        // SetMorphValue 1EEC38 loads +0x30, the posture quaternion's x, as
        // its CMorphTarget pointer and reads +0x18/+0x1C through it.
        62..=64 => {
            return Err(
                "runs CMorphModifier::SetMorphValue (no override on a CCamera or a null node), which loads the object's +0x30 posture x as a pointer and reads through it (1EEC38..1EEC48): memory outside any object",
            );
        }
        // 220D68..220D88: a nonzero name-controller object becomes +0x208,
        // the camera's or the target's (the session keeps both parents).
        25 => S::Parent208,
        // 220D90..220E1C: the same store from this frame's object, after
        // marking the controller's +0x60 when +0x208 is not next frame's.
        26 => S::Parent208Marked,
        27 => {
            return Err(
                "poses the object by CLookAtController::GetValue 1DE030 against its +0x208's +0xD0 (220E20..220F40): ApplyVector, Normalize3, an EE acosf and three RotateUnit products over the look-at node's world, which no port owner evaluates",
            );
        }
        30..=36 | 65..=78 => {
            return Err(
                "binds the entry's +0x0C through CreateControllers' material search (22B308..22B3A0), a vtable +0xB0 call past CCamera's vtable (the zero word at 14EA50 heads CCameraTransfer's): a jump to address 0",
            );
        }
        279 | 280 | 307 | 308 => {
            return Err(
                "stores the target's +0x20/+0x40 without the +0x50 rebuild flag MakeMatrix needs (1CEB58)",
            );
        }
        324..=331 => {
            return Err("stores a float over the object's vtable pointer at +0x00 (228E54)");
        }
        332 | 333 => S::Hemisphere370,
        334 | 335 => S::Hemisphere380,
        _ if target => {
            return Err(
                "stores a target field past the transform: outside a null node's 0x210-byte CHierarchicalObject (CreateObject 237F40, 23A770), else a field of the node's own class that the camera never reads and the background renderer owns",
            );
        }
        16..=18 | 193 | 194 | 285 | 286 | 289 | 290 | 314..=317 | 322 | 323 => S::Roll214,
        320 | 321 => S::Distance244,
        139 | 140 => S::Lens250,
        45..=47 => S::Angle260,
        293 | 294 => S::Field274,
        177 | 178 => S::Viewport290Xyz,
        179 | 180 => S::Viewport290W,
        181 | 182 => S::Viewport2a0Xyz,
        215 | 216 => S::Viewport2a0X,
        183 | 184 => S::Viewport2a0W,
        155 | 156 => S::Ratio27c,
        93 | 94 => S::Shake3f0,
        // CLight::CalcSpotCoefficient 1DCF00 has no CCamera override: 56-58
        // store +0x260, the field of view (222468/2224E4/22254C), and it then
        // writes only +0x26C/+0x270, which no CCamera code reads.
        56..=58 => S::Angle260,
        59..=61 | 295 | 296 => S::Projector278,
        // Types 89/90 run +0x3E4's +0xA80 renderer (223420..22343C); a
        // CCamera's +0x3E4 is the constructor's 0 (1B556C), which only
        // CopyBasisCameraParameter 1B4870 copies, so the case exits.
        89 | 90 => S::Nothing,
        99..=106 | 121..=128 | 141..=148 | 163 | 164 | 169..=176 => S::MatrixRewritten,
        107..=110 | 129..=132 | 149..=152 => S::MatrixRewrittenVector,
        91
        | 92
        | 97
        | 98
        | 133
        | 134
        | 159
        | 160
        | 187
        | 188
        | 227
        | 228
        | 261..=270
        | 291
        | 292
        | 318
        | 319 => S::NotCameraField,
        185 | 186 | 225 | 226 => S::NotCameraFieldVector,
        135 | 136 => S::Lens250Quad,
        137 | 138 | 213 | 214 | 233 | 234 => S::Angle260Quad,
        153 | 154 | 235 | 236 => S::Field274Quad,
        209 | 210 => S::Distance244Quad,
        283 | 284 => S::Distance244,
        157 | 158 => S::Centre280Quad,
        221 | 222 => S::Centre284,
        223 | 224 => S::Centre288,
        237 | 238 => S::SpotWidth290,
        239 | 240 => S::SpotHeight294,
        229 | 230 => S::PackedColour290,
        231 | 232 => S::PackedAlpha290,
        241 | 242 => S::PackedColour298,
        243 | 244 => S::PackedAlpha298,
        167 | 168 => S::Depth3cc,
        271 | 272 => S::Depth3d0,
        165 | 166 => S::Dof3c8,
        273 | 274 => S::Word3d4,
        275 | 276 => S::Bytes3d8,
        277 | 278 => S::Bytes3dc,
        113 | 114 => {
            return Err(
                "branches on +0x481 (223D30), which no CCamera code writes: operator new 237ED4 leaves it uninitialised heap",
            );
        }
        161 | 162 => {
            return Err(
                "stores a float over +0x3C0, the GS TEST word template the constructor builds (1B5548) and CPolygonObject::ChangeParameter (20E89C) and CParticleEngine::PrepareForRendering (201E7C) copy into their GS packets",
            );
        }
        217 | 218 => {
            return Err(
                "calls vtable +0xA0, CCamera::Clone 1B4820, with a stack vector as the source camera (226360): CopyBasisCameraParameter reads +0x244..+0x55C of SetValue's frame, stack this call never wrote",
            );
        }
        219 | 220 => {
            return Err(
                "calls vtable +0xA4 (226438), the zero word past CCamera's vtable (14EA44): a jump to address 0",
            );
        }
        37..=44 => {
            return Err(
                "is a model-renderer case: a CCamera's +0x6E is 4 (1B539C), not 0x500, so it stores +0x570 and calls vtable +0x8C (2213C4..2213D0), the zero word heading CCamera's CDmaCallback vtable (14EA2C): a jump to address 0",
            );
        }
        48..=55
        | 95
        | 96
        | 197
        | 198
        | 205..=208
        | 245..=248
        | 281
        | 282
        | 287
        | 288
        | 297..=306 => {
            return Err(
                "stores into the CDmaCallback subobject at CCamera +0x220 (its vtable pointer from 1B5384 and fields), which TransCameraMatrix 1B4A70 hands to CDmaManager::Add 141160: the DMA manager calls and links through float bits",
            );
        }
        111 | 112 | 115..=120 | 189..=192 | 199..=204 | 211 | 212 => {
            return Err(
                "stores into the DMA tag CCamera keeps at +0x230 (1B5524): the DMA controller then reads its count and address from float bits",
            );
        }
        249..=260 => return Err("stores into the GS packet CCamera keeps at +0x7D0 (1B5538)"),
        195 | 196 => {
            return Err(
                "stores a float into the CTargetObject +0x210 target pointer, which MakeMatrix then dereferences",
            );
        }
        310..=313 => {
            return Err(
                "runs COccluder::CalcPlane 1F5B60 (no CCamera override), which writes floats over the CDmaCallback vtable pointer at +0x220 and the DMA tag at +0x230",
            );
        }
    };
    let counted = !first
        && !matches!(type_id, 28 | 29)
        && store != S::NothingUnsampled
        && (0..=0x150).contains(&type_id);
    Ok((store, counted))
}

/// SetValue 2203F0's refusal for an entry's +3 lane nibble (220820) where the
/// case indexes an object by it. Types 12/13 store lane n at the
/// controller's +0x20 + 4n (220900..220914): lanes 0-2 are the Euler
/// scratch, lane 3 is +0x2C (no CSafController code reads it) and lane 11 is
/// +0x4C; the others overwrite the controller's bookkeeping. Types 80/81
/// store gpLightManager +0x310 + 4n (221A78/221AF8).
pub fn set_value_lane(type_id: i16, lane: u8) -> Result<(), &'static str> {
    let lane = lane & 0xf;
    match type_id {
        12 | 13 if !matches!(lane, 0..=3 | 11) => Err(
            "stores an Euler lane over the background SAF controller's own bookkeeping (+0x30 data block ~CSafController frees at 22BEB0, +0x38/+0x40 entry count and list every SetOneValue/SetValues loop rereads at 220328, +0x44 frame pointer Run reads at 229554, +0x48/+0x50..+0x5C controller and pool pointers): the next pass reads entries or frees memory at a float's address",
        ),
        80 | 81 if lane > 3 => Err(
            "stores gpLightManager +0x320.. past the ambient quad, fields the constructor 1E6740 clears that no port owner keeps",
        ),
        _ => Ok(()),
    }
}

/// SetValue 2203F0's refusal for a sampled value whose store leads to
/// undefined memory: types 275/276 lay a float's bytes over +0x3D8..+0x3DB,
/// and a +0x3DA of 1 sends MakeCameraMatrix to SetPosition from +0x3E4's
/// +0x20 (1B4E38..1B4E6C), where +0x3E4 is the constructor's 0 (1B556C).
pub fn set_value_sample_refusal(type_id: i16, sample: SetValueSample) -> Result<(), &'static str> {
    match (type_id, sample) {
        (275 | 276, SetValueSample::Scalar(value)) if value.to_le_bytes()[2] == 1 => Err(
            "lays a +0x3DA of 1, so every MakeCameraMatrix reads a position at address 0x20 through the null +0x3E4",
        ),
        // 277/278 lay the float's low byte over +0x3DC. Nonzero skips
        // SetRenderingContext in PrepareCameraForRendering (1B4BD4..1B4BE0),
        // the camera's FOGCOL and context-register packet (1B5600..1B568C,
        // FOGCOL from +0x540 at 1B47A0), so OnPaint (1F4E3C) leaves the GS
        // with whatever context last went out: CheckVu1Painting's sub-camera
        // switches (1F4C38) or its unconditional switch back (1F4C68).
        (277 | 278, SetValueSample::Scalar(value)) if value.to_le_bytes()[0] != 0 => Err(
            "lays a nonzero +0x3DC, so PrepareCameraForRendering skips SetRenderingContext (1B4BD4) and the scene draws with the FOGCOL whichever camera last uploaded its context in CheckVu1Painting's paint order (1F4C38/1F4C68); the port keeps no GS register file or cross-camera paint order",
        ),
        _ => Ok(()),
    }
}

impl AnimationValues {
    /// Folds one applied entry's SetValue store into these values, in list
    /// order. `lane` is the entry's +3 low nibble (220820): lanes past z
    /// land in the case's other stack temporaries, not the object. False
    /// when the sample is not the shape the case's GetValue call reads (a
    /// scalar case takes f0, a vector or quaternion case a stack quad), so
    /// the case would read stack or a register GetValue never wrote.
    #[must_use]
    pub fn store(&mut self, store: SetValueStore, sample: SetValueSample, lane: u8) -> bool {
        use SetValueSample as V;
        use SetValueStore as S;
        let lane = usize::from(lane & 0xf);
        let clamp_ambient = |value: f32| if value < 0.0 { 0.0 } else { value };
        match (store, sample) {
            (
                S::Nothing | S::Ratio27c | S::Projector278 | S::Visibility,
                V::None | V::Scalar(_),
            )
            | (S::NothingVector, V::Vector(_))
            | (S::NothingUnsampled, _) => {}
            // 220900..220914: lane 3 lands on +0x2C, which no CSafController
            // code reads; [`set_value_lane`] refuses the bookkeeping lanes.
            (S::EulerLane, V::Scalar(value)) => match lane {
                0..=2 => self.controller.euler_20[lane] = Some(value),
                3 => {}
                11 => self.controller.roll_4c = Some(value),
                _ => return false,
            },
            (S::ControllerRoll4c, V::Scalar(value)) => self.controller.roll_4c = Some(value),
            (S::Ambient310, V::Vector(value)) => {
                for (slot, value) in self.ambient_310.iter_mut().zip(value) {
                    *slot = Some(clamp_ambient(value));
                }
            }
            (S::Ambient310Lane, V::Scalar(value)) => match self.ambient_310.get_mut(lane) {
                Some(slot) => *slot = Some(clamp_ambient(value)),
                None => return false,
            },
            (S::FogColour540, V::Vector(value)) => {
                self.fog.colour_540 = value.map(|lane| Some(fog_colour_byte(lane)));
            }
            (S::FogColour540Lane, V::Scalar(value)) => {
                if let Some(slot) = self.fog.colour_540.get_mut(lane) {
                    *slot = Some(fog_colour_byte(value));
                }
            }
            (S::FogFarRate550, V::Scalar(value)) => self.fog.far_rate_550 = Some(value),
            (S::FogNearRate554, V::Scalar(value)) => self.fog.near_rate_554 = Some(value),
            (S::Parent208, V::Node(node))
            | (S::Parent208Marked, V::NodeFrames { now: node, .. }) => {
                if node.is_some() {
                    self.parent_208 = node;
                }
            }
            (S::Hemisphere370, V::Vector(value)) => self.hemisphere_370 = Some(value),
            (S::Hemisphere380, V::Vector(value)) => self.hemisphere_380 = Some(value),
            (S::MatrixRewritten | S::NotCameraField, V::Scalar(_))
            | (S::MatrixRewrittenVector | S::NotCameraFieldVector, V::Vector(_)) => {}
            (S::Lens250Quad, V::Vector(value)) => {
                self.field_250 = Some(value[0]);
                self.scale_254 = Some(value[1]);
            }
            (S::Angle260Quad, V::Vector(value)) => self.angle_260 = Some(value[0]),
            (S::Field274Quad, V::Vector(value)) => self.field_274 = Some(value[1]),
            (S::Distance244Quad, V::Vector(value)) => self.distance_244 = Some(value[1]),
            (S::Centre280Quad, V::Vector(value)) => {
                self.centre_284 = Some(value[1]);
                self.centre_288 = Some(value[2]);
            }
            (S::Centre284, V::Scalar(value)) => self.centre_284 = Some(value),
            (S::Centre288, V::Scalar(value)) => self.centre_288 = Some(value),
            // 226DA8..226DBC: neg.s into +0x288, mul.s by 2.0 into +0x290.
            (S::SpotWidth290, V::Scalar(value)) => {
                self.centre_288 = Some(-value);
                self.set_viewport_290(0, r5900::mul_register(2.0, value));
            }
            (S::SpotHeight294, V::Scalar(value)) => {
                self.set_viewport_290(1, r5900::mul_register(2.0, value));
            }
            // 226680..2266DC: each lane times 128.0, cvt.w.s, shifted into
            // place and ORed under the field's own top byte.
            (S::PackedColour290 | S::PackedColour298, V::Vector(value)) => {
                let lane = if store == S::PackedColour290 { 0 } else { 2 };
                let word = |value: f32| r5900::cvt_w_s(r5900::mul_register(128.0, value)) as u32;
                let bits = word(value[0]) | (word(value[1]) << 8) | (word(value[2]) << 16);
                self.pack_viewport_290(lane, 0xff00_0000, bits);
            }
            // 226A70..226AA4: the alpha times 128.0 into the top byte.
            (S::PackedAlpha290 | S::PackedAlpha298, V::Scalar(value)) => {
                let lane = if store == S::PackedAlpha290 { 0 } else { 2 };
                let alpha = r5900::cvt_w_s(r5900::mul_register(128.0, value)) as u32;
                self.pack_viewport_290(lane, 0x00ff_ffff, alpha << 24);
            }
            (S::Depth3cc, V::Scalar(value)) => self.depth_3cc = Some(value.to_bits()),
            (S::Depth3d0, V::Scalar(value)) => self.depth_3d0 = Some(value.to_bits()),
            (S::Dof3c8, V::Scalar(value)) => self.dof_3c8 = Some(value),
            (S::Word3d4, V::Scalar(value)) => self.word_3d4 = Some(value.to_bits()),
            (S::Bytes3d8 | S::Bytes3dc, V::Scalar(value)) => {
                let first = if store == S::Bytes3d8 { 0 } else { 4 };
                for (slot, byte) in self.bytes_3d8[first..first + 4]
                    .iter_mut()
                    .zip(value.to_le_bytes())
                {
                    *slot = Some(byte);
                }
            }
            (S::Position, V::Vector(value)) => {
                self.position = Some(value);
                self.position_lanes = [None; 3];
            }
            (S::PositionLane | S::PositionX, V::Scalar(value)) => {
                let lane = if store == S::PositionX { 0 } else { lane };
                if lane < 3 {
                    match self.position.as_mut() {
                        Some(position) => position[lane] = value,
                        None => self.position_lanes[lane] = Some(value),
                    }
                }
            }
            (S::Posture, V::Quaternion(value)) => self.posture = Some(value),
            (S::Scale, V::Vector(value)) => {
                self.scale = Some(value);
                self.scale_lanes = [None; 3];
            }
            (S::ScaleLane, V::Scalar(value)) => {
                if lane < 3 {
                    match self.scale.as_mut() {
                        Some(scale) => scale[lane] = value,
                        None => self.scale_lanes[lane] = Some(value),
                    }
                }
            }
            (S::Roll214, V::Scalar(value)) => self.roll_214 = Some(value),
            (S::Distance244, V::Scalar(value)) => self.distance_244 = Some(value),
            (S::Lens250, V::Scalar(value)) => {
                self.field_250 = Some(value);
                self.scale_254 = Some(value);
            }
            (S::Angle260, V::Scalar(value)) => self.angle_260 = Some(value),
            (S::Field274, V::Scalar(value)) => self.field_274 = Some(value),
            (S::Viewport290Xyz, V::Vector(value)) => {
                for (lane, value) in value.into_iter().enumerate() {
                    self.set_viewport_290(lane, value);
                }
            }
            (S::Viewport290W, V::Scalar(value)) => self.viewport_290[3] = Some(value),
            (S::Viewport2a0Xyz, V::Vector(value)) => {
                for (slot, value) in self.viewport_2a0.iter_mut().zip(value) {
                    *slot = Some(value);
                }
            }
            (S::Viewport2a0X, V::Scalar(value)) => self.viewport_2a0[0] = Some(value),
            (S::Viewport2a0W, V::Scalar(value)) => self.viewport_2a0[3] = Some(value),
            (S::Shake3f0, V::Scalar(value)) => self.shake_3f0 = Some(value),
            _ => return false,
        }
        true
    }

    /// A whole +0x290 lane: an earlier packed store no longer matters.
    fn set_viewport_290(&mut self, lane: usize, value: f32) {
        self.viewport_290[lane] = Some(value);
        self.viewport_290_packed[lane] = None;
    }

    /// A packed store over one +0x290 lane: `(field & keep) | bits`.
    fn pack_viewport_290(&mut self, lane: usize, keep: u32, bits: u32) {
        match (
            self.viewport_290[lane].as_mut(),
            self.viewport_290_packed[lane].as_mut(),
        ) {
            (Some(value), _) => *value = f32::from_bits((value.to_bits() & keep) | bits),
            (None, Some([mask, or])) => {
                *mask &= keep;
                *or = (*or & keep) | bits;
            }
            (None, None) => self.viewport_290_packed[lane] = Some([keep, bits]),
        }
    }

    /// SetOneValue's stores on one object (`lens` for the camera only).
    pub fn apply(&self, object: &mut SceneObject, lens: Option<&mut CameraLens>) {
        if let Some(position) = self.position {
            object.position = position;
        }
        for (slot, lane) in object.position.iter_mut().zip(self.position_lanes) {
            if let Some(value) = lane {
                *slot = value;
            }
        }
        let mut rebuild = false;
        if let Some(posture) = self.posture {
            object.posture = Some(posture);
            rebuild = true;
        }
        if let Some(scale) = self.scale {
            object.scale = scale;
            rebuild = true;
        }
        for (slot, lane) in object.scale.iter_mut().zip(self.scale_lanes) {
            if let Some(value) = lane {
                *slot = value;
                rebuild = true;
            }
        }
        if rebuild {
            object.rebuild_basis();
        }
        let Some(lens) = lens else {
            return;
        };
        let scalars = [
            (self.roll_214, &mut lens.roll_214),
            (self.distance_244, &mut lens.distance_244),
            (self.field_250, &mut lens.field_250),
            (self.scale_254, &mut lens.scale_254),
            (self.angle_260, &mut lens.angle_260),
            (self.field_274, &mut lens.field_274),
            (self.shake_3f0, &mut lens.shake_3f0),
        ];
        for (value, slot) in scalars {
            if let Some(value) = value {
                *slot = value;
            }
        }
        for (slot, value) in lens.viewport_290.iter_mut().zip(self.viewport_290) {
            if let Some(value) = value {
                *slot = value;
            }
        }
        for (slot, value) in lens.viewport_2a0.iter_mut().zip(self.viewport_2a0) {
            if let Some(value) = value {
                *slot = value;
            }
        }
        for (slot, packed) in lens.viewport_290.iter_mut().zip(self.viewport_290_packed) {
            if let Some([keep, bits]) = packed {
                *slot = f32::from_bits((slot.to_bits() & keep) | bits);
            }
        }
        for (value, slot) in [
            (self.centre_284, &mut lens.centre_284),
            (self.centre_288, &mut lens.centre_288),
            (self.dof_3c8, &mut lens.dof_3c8),
        ] {
            if value.is_some() {
                *slot = value;
            }
        }
        for (value, slot) in [
            (self.depth_3cc, &mut lens.depth_3cc),
            (self.depth_3d0, &mut lens.depth_3d0),
            (self.word_3d4, &mut lens.word_3d4),
        ] {
            if value.is_some() {
                *slot = value;
            }
        }
        for (index, byte) in self.bytes_3d8.into_iter().enumerate() {
            let Some(byte) = byte else { continue };
            lens.stored_3d8[index] = Some(byte);
            // +0x3DD and +0x3DE are the near-plane flag and the distance
            // tracking MakeCameraMatrix (1B5028) and CCamera::Run (1B4594) test.
            match index {
                5 => lens.flag_3dd = byte,
                6 => lens.track_3de = byte != 0,
                _ => {}
            }
        }
    }
}

impl Default for TickInput {
    fn default() -> Self {
        Self {
            sync_count: SYNC_COUNT,
            screen: [576, 416],
            display_mode: DisplayMode::FourThree,
            capture_source: None,
            rail: None,
            animation: None,
            background: None,
        }
    }
}

/// The projection subset `lycoris_assets::camera::CameraProjectionState`
/// carries, in its field names, plus the screen placement
/// `lycoris_render::view::ScreenPlacement` carries.
///
/// This crate cannot name either type — `lycoris-engine` depends on
/// `lycoris-core` and `lycoris-formats` only — so `lycoris_render::view`
/// converts (`view::apply_camera_frame`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraFrame {
    pub world: MatrixRows,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub roll: f32,
    pub ratio_27c: f32,
    pub viewport_290: [f32; 4],
    pub viewport_2a0: [f32; 4],
    pub scale_254: f32,
    pub scale_258: f32,
    pub angle_260: f32,
    pub field_274: f32,
    pub flag_3dd: u8,

    pub shake_3f0: f32,
    pub shake_3f4: f32,

    pub scale_x: f32,
    pub scale_y: f32,
    pub near_z: f32,
    /// The active camera's stored screen centre and ScreenMatrix depth words
    /// (MakeCameraMatrix 1B505C..1B5080); `None` keeps the renderer's own.
    pub centre_284: Option<f32>,
    pub centre_288: Option<f32>,
    pub depth_3cc: Option<u32>,
    pub depth_3d0: Option<u32>,
    /// A stored +0x3DC byte: nonzero skips SetRenderingContext in
    /// PrepareCameraForRendering (1B4BD4..1B4BE0). It selects no GS context:
    /// the packet it gates carries FOGCOL and fixed context-1 registers, and
    /// [`set_value_sample_refusal`] refuses the nonzero store, so a frame
    /// only ever carries the constructor's 0 (1B5430).
    pub context_3dc: Option<u8>,
}

// ---------------------------------------------------------------------------
// The system
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum CameraMode {
    #[default]
    None,
    Rlh,
    Animation,
    Rail,
    PointToPoint,
    CharacterPosition,
}

impl CameraMode {
    #[must_use]
    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            0 => Self::None,
            1 => Self::Rlh,
            2 => Self::Animation,
            3 => Self::Rail,
            4 => Self::PointToPoint,
            5 => Self::CharacterPosition,
            _ => return None,
        })
    }

    #[must_use]
    pub fn as_byte(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraSystem {
    mode: CameraMode,
    pub orbit: orbit::OrbitCamera,
    /// `+0x01`.
    suspend: u8,
    /// USA rail byte+5 bit4, also camera-system+0x10D: pending selection.
    rail_busy: bool,

    moving: u16,
    /// `+0x04`, the zoom base.
    zoom_base: f32,

    field_08: f32,

    field_0c: f32,
    /// `+0x18` + `4 * kind`.
    slots: [Option<CameraRate>; 8],
    camera: SceneObject,
    target: SceneObject,
    camera_parent: Option<CameraParent>,
    /// The target's +0x208 when SetValue type 25 or 26 made it a background
    /// node (220D88, 220E1C), as that node is this Run.
    target_parent: Option<SceneObject>,
    /// The camera's CTargetObject +0x210: SelectCamera (27A180) leaves the
    /// incoming camera's own, and only SetCameraTarget (27A0F8) points it at
    /// +0x14 again.
    look: CameraLook,
    lens: CameraLens,
    capture: CharacterCapture,
    /// `+0xF0`. `0` snaps the target onto the captured position, `1` leaves it.
    target_coefficient: f32,

    coefficient_rate: Option<CameraRate>,
    /// CCharacterCapture+0xA0's native vector interpolation owner.
    capture_offset_rate: Option<CameraRate>,

    y_clamp: [f32; 2],
    camera_vibration: Vec<VibrationVector>,
    target_vibration: Vec<VibrationVector>,
    noise: VibrationNoise,

    flag_2c4: bool,
    flag_2c5: bool,
    flag_2c6: bool,

    fog_colour_anim: Option<FogColourAnim>,

    environment_colour: Option<u32>,
    diagnostics: Vec<CameraDiagnostic>,
    /// gpCameraManager+0x90's CAutoFocus (USA 1B3270).
    #[serde(default)]
    pub auto_focus: crate::world::auto_focus::AutoFocus,
}

impl Default for CameraSystem {
    fn default() -> Self {
        Self {
            mode: CameraMode::None,
            orbit: orbit::OrbitCamera::default(),
            suspend: 0,
            rail_busy: false,
            moving: 0,
            zoom_base: 1.0,

            field_08: 2.8,
            field_0c: 10_000.0,
            slots: [const { None }; 8],
            camera: SceneObject::default(),
            // InitBgCamera27AAB0..27AACC constructs its fallback target at
            // (0, 0, 1000), with constructor identity rotation and scale.
            target: SceneObject {
                position: [0.0, 0.0, 1000.0],
                ..SceneObject::default()
            },
            camera_parent: None,
            target_parent: None,
            // A system whose camera has been through SetCameraTarget; the
            // session's InitBgCamera state is `CameraLook::Posture`.
            look: CameraLook::Target,
            lens: CameraLens::default(),
            capture: CharacterCapture::default(),
            target_coefficient: 0.0,
            coefficient_rate: None,
            capture_offset_rate: None,
            y_clamp: [f32::MIN, f32::MAX],
            camera_vibration: Vec::new(),
            target_vibration: Vec::new(),
            noise: VibrationNoise(0),
            flag_2c4: false,
            flag_2c5: false,
            flag_2c6: true,
            fog_colour_anim: None,
            environment_colour: None,
            diagnostics: Vec::new(),
            auto_focus: crate::world::auto_focus::AutoFocus::default(),
        }
    }
}

impl CameraSystem {
    /// Heap retained by this value when a camp camera push parks it outside
    /// the live camera slot. Inline controllers and lens fields are counted by
    /// the enclosing `SessionCamera` value; only their Vec buffers appear here.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let rate_bytes = |rate: &CameraRate| {
            rate.controller.points.capacity() * std::mem::size_of::<ControlPoint>()
        };
        self.slots.iter().flatten().map(rate_bytes).sum::<usize>()
            + self.coefficient_rate.as_ref().map_or(0, rate_bytes)
            + self.capture_offset_rate.as_ref().map_or(0, rate_bytes)
            + self
                .fog_colour_anim
                .as_ref()
                .map_or(0, |fog| rate_bytes(&fog.rate))
            + self.camera_vibration.capacity() * std::mem::size_of::<VibrationVector>()
            + self.target_vibration.capacity() * std::mem::size_of::<VibrationVector>()
            + self.diagnostics.capacity() * std::mem::size_of::<CameraDiagnostic>()
    }

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn mode(&self) -> CameraMode {
        self.mode
    }

    #[must_use]
    pub fn rail_busy(&self) -> bool {
        self.rail_busy
    }

    #[must_use]
    pub fn is_suspended(&self) -> bool {
        self.suspend != 0
    }

    /// USA type5/flag1: Animation, any of eight scalar/vector slots, or
    /// Rail with the retained pending-selection bit. Mode alone never holds.
    #[must_use]
    pub fn is_movement_waiting(&self) -> bool {
        self.mode == CameraMode::Animation
            || self.slots.iter().any(Option::is_some)
            || (self.mode == CameraMode::Rail && self.rail_busy)
    }

    pub fn release_rail_interpolator(&mut self) {
        self.rail_busy = false;
    }

    pub fn play_fog_colour_anim(
        &mut self,
        flags: u32,
        duration: f32,
        from: Option<[f32; 3]>,
        to: [f32; 3],
        current: u32,
    ) -> io::Result<()> {
        if self.fog_colour_anim.is_some() {
            if flags & FOG_ANIM_KEEP_RUNNING != 0 {
                return Ok(());
            }
            self.fog_colour_anim = None;
        }

        let start = from.unwrap_or_else(|| {
            std::array::from_fn(|lane| {
                f32::from((current >> (8 * lane)) as u8) / ENVIRONMENT_COLOUR_SCALE
            })
        });
        if duration > 0.0 {
            self.fog_colour_anim = Some(FogColourAnim::set_param(flags, duration, start, to)?);
        } else if duration == 0.0 {
            self.fog_colour_anim = Some(FogColourAnim::set_param(flags, 1.0, start, to)?);
            self.environment_colour = Some(environment_colour_word(to));
        }
        Ok(())
    }

    #[must_use]
    pub fn fog_colour_anim(&self) -> Option<&FogColourAnim> {
        self.fog_colour_anim.as_ref()
    }

    pub fn set_wld_fog_colour(
        &mut self,
        day_colour: Option<[f32; 3]>,
        sync_count: f32,
    ) -> Option<u32> {
        let mut colour = day_colour;
        if let Some(anim) = self.fog_colour_anim.as_mut() {
            colour = Some(anim.run(sync_count));
        }
        let word = environment_colour_word(colour?);
        self.environment_colour = Some(word);
        Some(word)
    }

    #[must_use]
    pub fn environment_colour(&self) -> Option<u32> {
        self.environment_colour
    }

    pub fn set_environment_colour(&mut self, word: u32) {
        self.environment_colour = Some(word & 0x00ff_ffff);
    }
    #[must_use]
    pub fn moving(&self) -> u16 {
        self.moving
    }
    #[must_use]
    pub fn zoom_base(&self) -> f32 {
        self.zoom_base
    }
    pub fn lens(&self) -> &CameraLens {
        &self.lens
    }
    pub fn lens_mut(&mut self) -> &mut CameraLens {
        &mut self.lens
    }
    #[must_use]
    pub fn camera(&self) -> SceneObject {
        self.camera
    }
    #[must_use]
    pub fn target(&self) -> SceneObject {
        self.target
    }

    #[must_use]
    pub fn camera_has_parent(&self) -> bool {
        self.camera_parent.is_some()
    }

    #[must_use]
    pub fn camera_parent_follows_target(&self) -> bool {
        self.camera_parent == Some(CameraParent::CurrentTarget)
    }

    pub fn camera_world_position(&self) -> io::Result<[f32; 3]> {
        let local = self.camera.world_position();
        match self.camera_parent {
            None => Ok(local),
            Some(CameraParent::CurrentTarget) => self.target_world_object()?.transform_child(local),
            Some(CameraParent::RetainedTarget(parent)) => parent.transform_child(local),
        }
    }

    /// The target as its MakeMatrix (1CEAF0) leaves it: with a +0x208
    /// parent, its +0xD0 is the parent's +0xD0 times its own (1CEBF0..
    /// 1CEC04), and its pivot then goes through that product.
    fn target_world_object(&self) -> io::Result<SceneObject> {
        let Some(parent) = self.target_parent else {
            return Ok(self.target);
        };
        let rows = parent.basis.ok_or_else(|| {
            unsupported("camera target hierarchy parent has no qualified rotation/scale basis")
        })?;
        let basis = match self.target.basis {
            Some(own) => Some(std::array::from_fn(|row| {
                std::array::from_fn(|column| {
                    (rows[row][0] * own[0][column] + rows[row][1] * own[1][column])
                        + rows[row][2] * own[2][column]
                })
            })),
            None if self.target.pivot[..3] == [0.0; 3] => None,
            None => {
                return Err(unsupported(
                    "a camera target with a hierarchy parent has no qualified basis for its pivot",
                ));
            }
        };
        Ok(SceneObject {
            position: parent.transform_child(self.target.position)?,
            basis,
            ..self.target
        })
    }

    /// SetValue type 25/26's +0x208 on the target (220D88, 220E1C): a
    /// background node, kept as it is this Run (the session refreshes it
    /// every Run by name).
    pub(crate) fn set_target_node_parent(&mut self, parent: Option<SceneObject>) {
        self.target_parent = parent;
    }

    /// USA Command51 modes14/15 at 2D76C8/2D76E8. This does not rewrite local
    /// positions, release animation controllers, or alter the camera mode.
    pub fn bind_camera_target(&mut self, bind: bool) -> io::Result<()> {
        if bind {
            self.target_world_object()?
                .transform_child(self.camera.world_position())?;
            self.camera_parent = Some(CameraParent::CurrentTarget);
        } else {
            self.camera_parent = None;
        }
        Ok(())
    }

    pub(crate) fn retained_camera_parent(&self) -> Option<SceneObject> {
        match self.camera_parent {
            Some(CameraParent::RetainedTarget(parent)) => Some(parent),
            _ => None,
        }
    }

    /// SetValue type 25's +0x208: a background node, kept as the object it
    /// is this Run (the session refreshes it every Run by name).
    pub(crate) fn set_node_parent(&mut self, parent: SceneObject) {
        self.camera_parent = Some(CameraParent::RetainedTarget(parent));
    }

    pub(crate) fn update_retained_camera_parent(&mut self, parent: SceneObject) {
        if matches!(self.camera_parent, Some(CameraParent::RetainedTarget(_))) {
            self.camera_parent = Some(CameraParent::RetainedTarget(parent));
        }
    }

    pub(crate) fn restore_parent_as_target(&mut self) {
        if let Some(parent) = self.retained_camera_parent() {
            self.target = parent;
            self.camera_parent = Some(CameraParent::CurrentTarget);
        }
    }

    pub(crate) fn fold_scene_parent_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0xca51_0208);
        self.camera.fold_digest(word);
        self.target.fold_digest(word);
        match self.camera_parent {
            None => word(0),
            Some(CameraParent::CurrentTarget) => word(1),
            Some(CameraParent::RetainedTarget(parent)) => {
                word(2);
                parent.fold_digest(word);
            }
        }
        if let Some(parent) = self.target_parent {
            word(0x7a52_0208);
            parent.fold_digest(word);
        }
        match self.look {
            CameraLook::Target => word(0),
            CameraLook::Object(look) => {
                word(1);
                look.fold_digest(word);
            }
            CameraLook::Posture => word(2),
        }
    }

    /// The camera's +0x210.
    #[must_use]
    pub fn camera_look(&self) -> CameraLook {
        self.look
    }

    /// SelectCamera 27A180 installs a camera with its own +0x210.
    pub(crate) fn set_camera_look(&mut self, look: CameraLook) {
        self.look = look;
    }
    #[must_use]
    pub fn capture(&self) -> &CharacterCapture {
        &self.capture
    }
    #[must_use]
    pub fn target_coefficient(&self) -> f32 {
        self.target_coefficient
    }
    #[must_use]
    pub fn slot(&self, kind: MoveKind) -> Option<&CameraRate> {
        self.slots[kind as usize].as_ref()
    }
    #[must_use]
    pub fn diagnostics(&self) -> &[CameraDiagnostic] {
        &self.diagnostics
    }
    pub fn take_diagnostics(&mut self) -> Vec<CameraDiagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn set_noise_seed(&mut self, seed: u32) {
        self.noise = VibrationNoise(seed);
    }

    #[must_use]
    pub fn noise_seed(&self) -> u32 {
        self.noise.0
    }
    pub fn set_camera_position(&mut self, position: [f32; 3]) {
        self.camera.position = position;
    }
    pub fn set_target_position(&mut self, position: [f32; 3]) {
        self.target.position = position;
    }
    pub fn set_suspended(&mut self, suspended: bool) {
        self.suspend = u8::from(suspended);
    }
    pub fn halt_byte(&self) -> u8 {
        self.suspend
    }
    /// USA PushCameraHalt2C1F98..1FAC updates the selected bits only.
    pub fn set_halt(&mut self, bits: u8, mask: u8) {
        self.suspend = (self.suspend & !mask) | (bits & mask);
    }

    // -- script entry points -------------------------------------------------

    pub fn select_camera(&mut self, lens: Option<CameraLens>, position: Option<[f32; 3]>) {
        // USA SelectCamera27A1E8/27A200 clears both outgoing and incoming
        // camera parents, including selection of the already active camera.
        self.camera_parent = None;
        self.camera.pivot = [0.0, 0.0, 0.0, 1.0];
        if let Some(lens) = lens {
            self.lens = lens;
        }
        if let Some(position) = position {
            self.camera.position = position;
        }
        self.lens.scale_254 = 1.0;
        self.lens.roll_214 = 0.0;
        self.lens.field_250 = self.field_08.clamp(FIELD_250_FLOOR, FIELD_250_CEILING);
        self.lens.distance_244 = self.field_0c;
        self.lens.track_3de = self.flag_2c6;
        self.lens.manager_3e0 = self.flag_2c4;
        self.lens.manager_3e1 = self.flag_2c5;
        // 27A21C..27A2A8 also store +0x3DE, +0x3DF (0), +0x3D4 (1), +0x3D8
        // (3) and +0x3D9 (1), the values a lens without stores stands for.
        self.lens.word_3d4 = None;
        for byte in [0usize, 1, 6, 7] {
            self.lens.stored_3d8[byte] = None;
        }
        // 27A2B8..27A2F8 also deletes the scale and roll rate controllers it
        // just reset (+24/+28), so a zoom an event left running cannot carry
        // into the newly selected camera.
        self.slots[MoveKind::Scale254 as usize] = None;
        self.slots[MoveKind::Roll as usize] = None;
    }

    pub fn set_camera_target(&mut self, position: Option<[f32; 3]>) {
        self.select_target_object(None, position, false);
    }

    pub(crate) fn set_camera_object(&mut self, object: SceneObject) {
        self.camera = object;
    }

    pub(crate) fn select_target_object(
        &mut self,
        object: Option<SceneObject>,
        position: Option<[f32; 3]>,
        same_object: bool,
    ) {
        // SetCameraTarget27A0B4..27A0C8 clears the outgoing target's pivot.
        // Its base matrix remains usable through the camera's retained parent.
        self.target.pivot = [0.0, 0.0, 0.0, 1.0];
        if !same_object && self.camera_parent_follows_target() {
            self.camera_parent = Some(CameraParent::RetainedTarget(self.target));
        }
        if let Some(object) = object {
            self.target = object;
        }
        if let Some(position) = position {
            self.target.position = position;
        }
        // 27A0EC: the incoming +0x14's +0x208 is 0 before its SetOneValue.
        self.target_parent = None;
        // 27A0F0..27A0F8: the active camera's +0x210 is +0x14 again.
        self.look = CameraLook::Target;
    }

    pub fn clear_mode(&mut self) {
        self.mode = CameraMode::None;
        self.moving = 0;
        self.slots[0] = None;
        self.slots[1] = None;
    }

    pub fn set_character_position_mode(&mut self) {
        self.mode = CameraMode::CharacterPosition;
        self.moving = 0;
        self.slots[0] = None;
        self.slots[1] = None;
    }

    /// MoveCameraRail 279D10. USA StartRailCam returns 1 on its only exit
    /// (2C02C4), so the rail always starts.
    pub fn move_camera_rail(&mut self, duration: f32) -> io::Result<()> {
        if !duration.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native rail start has an unqualified nonfinite duration",
            ));
        }
        self.release_rail_interpolator();
        self.rail_busy = duration != 0.0;
        self.mode = CameraMode::Rail;
        self.moving = 0;
        self.slots[0] = None;
        self.slots[1] = None;
        Ok(())
    }

    pub fn move_camera_etc(&mut self, kind: MoveKind, flags: MoveFlags, records: &[MoveRecord]) {
        self.slots[kind as usize] = None;
        let Some(last) = records.last() else {
            return;
        };
        if records.len() < 2 && records[0].frames == 0 {
            self.snap(kind, records[0]);
            return;
        }
        let captured = self.capture_value(kind);
        if kind == MoveKind::TargetPosition {
            self.capture.reset();
            self.capture_offset_rate = None;
            self.capture.flags_05 |= 0x20;
            self.set_camera_target_coefficient(1.0, 0.0);
        }
        if kind.is_vector() {
            if self.mode == CameraMode::PointToPoint {
                self.moving |= 1 << (kind as u16);
            } else {
                self.mode = CameraMode::PointToPoint;
                self.moving = 1 << (kind as u16);
            }
        }
        let mut points = Vec::new();
        if records[0].frames != 0 {
            points.push(ControlPoint::new(0.0, captured));
        }
        for record in records {
            points.push(ControlPoint::new(
                f32::from(record.frames),
                record.value(kind),
            ));
        }
        if !flags.linear() {
            if points.len() >= 3 {
                self.diagnostics
                    .push(CameraDiagnostic::MultiKeyTangentUnverified);
            }
            if kind.is_vector() {
                calc_tangent_vector(&mut points, flags.ease_in(), flags.ease_out());
            } else {
                calc_tangent_scalar(&mut points, flags.ease_in(), flags.ease_out());
            }
        }
        let lanes = if kind.is_vector() { 3 } else { 1 };
        let Ok(controller) = Controller::new(flags.linear(), lanes, points) else {
            return;
        };
        self.slots[kind as usize] = Some(CameraRate::new(controller, f32::from(last.frames)));
    }

    pub fn move_camera_etc2(
        &mut self,
        kind: MoveKind,
        flags: MoveFlags,
        first: f32,
        second: f32,
        frames: f32,
    ) {
        if frames < 0.0 {
            self.move_camera_etc(kind, flags, &[]);
            return;
        }
        let count = frames as u32 as u16;
        if first < 0.0 || frames <= 0.0 {
            self.move_camera_etc(kind, flags, &[MoveRecord::scalar(second, count)]);
        } else {
            self.move_camera_etc(
                kind,
                flags,
                &[
                    MoveRecord::scalar(first, 0),
                    MoveRecord::scalar(second, count),
                ],
            );
        }
    }

    pub fn set_camera_target_coefficient(&mut self, coefficient: f32, duration: f32) {
        if duration == 0.0 {
            self.target_coefficient = 1.0 - coefficient;
            self.coefficient_rate = None;
            return;
        }
        let from = self.target_coefficient;
        let to = 1.0 - coefficient;
        let points = vec![
            ControlPoint::new(0.0, [from, 0.0, 0.0]),
            ControlPoint::new(duration, [to, 0.0, 0.0]),
        ];
        if let Ok(controller) = Controller::new(true, 1, points) {
            self.coefficient_rate = Some(CameraRate::new(controller, duration + 0.1));
        }
    }

    pub fn set_camera_flags(&mut self, bit0: bool, bit1: bool, bit2: bool) {
        self.flag_2c4 = bit0;
        self.flag_2c5 = bit1;
        self.flag_2c6 = bit2;
        self.lens.manager_3e0 = bit0;
        self.lens.manager_3e1 = bit1;
        self.lens.track_3de = bit2;
    }

    /// Battle TaskEnd USA3D3360..3374 clears the two camera-manager
    /// filtering bytes and their active-lens copies, retaining the track bit.
    pub fn clear_battle_filter_flags(&mut self) {
        self.flag_2c4 = false;
        self.flag_2c5 = false;
        self.lens.manager_3e0 = false;
        self.lens.manager_3e1 = false;
    }

    /// GameModeChangeProc_Field USA2C4440..4444 resets the mode and
    /// movement word before deleting its owned scene camera/target objects.
    /// The independent capture/rate controllers are retained here.
    pub fn clear_scene_process_state(&mut self) {
        self.mode = CameraMode::None;
        self.moving = 0;
    }

    pub fn arm_capture(&mut self, coefficient: f32) {
        self.capture.reset();
        self.capture_offset_rate = None;
        self.capture.flags_05 |= 0x20;
        if coefficient < 0.0 {
            self.capture.life_0c = 1.0;
            self.capture.flags_05 |= 0x80;
        } else {
            self.capture.life_0c = coefficient;
            self.capture.flags_05 &= !0x80;
        }
        self.capture.enable_position(false, false, false);
        self.capture.enable_posture(false, false, false);
    }

    pub fn set_capture_offset(&mut self, offset: [f32; 3], rotate: bool) {
        self.capture.enable_position(true, true, true);
        self.capture.offset_20 = [offset[0], offset[1], offset[2], 0.0];
        self.capture.flags_04 &= !0x40;
        self.capture.flags_04 |= u8::from(rotate) << 6;
    }

    /// Command55 USA2D6718..6768 stores Euler's quaternion at capture+40.
    pub fn set_capture_posture(&mut self, euler: [f32; 3], alternate_product: bool) {
        self.capture.enable_posture(true, true, true);
        self.capture.posture_offset_40 = crate::dynamics::root_quaternion(euler);
        self.capture.flags_05 = (self.capture.flags_05 & !8) | (u8::from(alternate_product) << 3);
    }

    /// USA290D90 uses two Hermite keys with zero tangent inputs and a +.1
    /// end margin. An immediate write retains an already allocated owner.
    pub fn set_capture_offset_over_time(
        &mut self,
        offset: [f32; 3],
        duration: f32,
        rotate: bool,
    ) -> io::Result<()> {
        if !duration.is_finite() || duration < 0.0 || !offset.into_iter().all(f32::is_finite) {
            return Err(unsupported("invalid capture position interpolation"));
        }
        if duration == 0.0 {
            self.set_capture_offset(offset, rotate);
            return Ok(());
        }
        let from = std::array::from_fn(|lane| self.capture.offset_20[lane]);
        let controller = Controller::new(
            false,
            3,
            vec![
                ControlPoint::new(0.0, from),
                ControlPoint::new(duration, offset),
            ],
        )?;
        self.capture_offset_rate =
            Some(CameraRate::new(controller, duration + AUTO_RATE_END_MARGIN));
        self.capture.enable_position(true, true, true);
        self.capture.flags_04 = (self.capture.flags_04 & !0x40) | (u8::from(rotate) << 6);
        Ok(())
    }

    pub(crate) fn fold_capture_offset_digest(&self, fold: &mut dyn FnMut(u32)) {
        if self.mode == CameraMode::CharacterPosition {
            // What CameraProcess_CharaPos reads: capture +0x10 and +0x50.
            fold(0xca90_0050);
            for value in self
                .capture
                .position_10
                .into_iter()
                .chain(self.capture.matrix_50.into_iter().flatten())
            {
                fold(value.to_bits());
            }
        }
        if self.capture.flags_04 & 0x80 != 0
            || self.capture.posture_30 != [0.0, 0.0, 0.0, 1.0]
            || self.capture.posture_offset_40 != [0.0, 0.0, 0.0, 1.0]
        {
            fold(0xca90_0040);
            fold(u32::from(self.capture.flags_04));
            fold(u32::from(self.capture.flags_05));
            fold(self.capture.life_0c.to_bits());
            for value in self
                .capture
                .posture_30
                .into_iter()
                .chain(self.capture.posture_offset_40)
            {
                fold(value.to_bits());
            }
        }
        if self.capture_offset_rate.is_none() && self.capture.offset_20 == [0.0; 4] {
            return;
        }
        fold(0xca90_00a0);
        for value in self.capture.offset_20 {
            fold(value.to_bits());
        }
        fold(u32::from(self.capture.flags_04));
        fold(self.capture.life_0c.to_bits());
        for rate in [
            &self.capture_offset_rate,
            &self.slots[MoveKind::Scale254 as usize],
        ] {
            fold(u32::from(rate.is_some()));
            if let Some(rate) = rate {
                for value in [rate.time, rate.speed, rate.end] {
                    fold(value.to_bits());
                }
                fold(u32::from(rate.controller.linear));
                fold(rate.controller.lanes as u32);
                fold(rate.controller.points.len() as u32);
                for point in &rate.controller.points {
                    fold(point.frame.to_bits());
                    for value in point
                        .value
                        .into_iter()
                        .chain(point.tangent_in)
                        .chain(point.tangent_out)
                    {
                        fold(value.to_bits());
                    }
                }
            }
        }
    }

    pub fn set_target_y_clamp(&mut self, low: f32, high: f32) {
        self.y_clamp = [low, high];
    }

    /// Command03 type5 flags 2/4 (USA CVariousTrigger::Checking 2F38F0..2F3964):
    /// the camera (+0x280) or target (+0x2A0) vibration list is non-empty.
    #[must_use]
    pub fn vibration_waiting(&self, camera: bool, target: bool) -> bool {
        (camera && !self.camera_vibration.is_empty())
            || (target && !self.target_vibration.is_empty())
    }

    pub fn push_vibration(&mut self, vector: VibrationVector, on_target: bool) {
        if on_target {
            self.target_vibration.push(vector);
        } else {
            self.camera_vibration.push(vector);
        }
    }

    pub(crate) fn fold_vibration_digest(&self, word: &mut dyn FnMut(u32)) {
        if self.camera_vibration.is_empty() && self.target_vibration.is_empty() {
            return;
        }
        word(0xca57_0001);
        word(self.noise.0);
        for manager in [&self.camera_vibration, &self.target_vibration] {
            word(manager.len() as u32);
            for vector in manager {
                vector.fold_digest(word);
            }
        }
    }

    pub fn clear_vibration(&mut self, camera: bool, target: bool) {
        if camera {
            self.camera_vibration.clear();
            self.camera.pivot = [0.0, 0.0, 0.0, 1.0];
        }
        if target {
            self.target_vibration.clear();
            self.target.pivot = [0.0, 0.0, 0.0, 1.0];
        }
    }

    // -- the tick ------------------------------------------------------------

    pub fn run(&mut self, input: &TickInput) -> io::Result<CameraFrame> {
        self.run_with_orbit_scene(input, |_, _, _| Ok((0.0, None)))
    }

    pub fn set_orbit_mode(&mut self, flags: u32, suppressed: bool) {
        self.mode = CameraMode::Rlh;
        self.moving = u16::from(suppressed);
        self.slots[0] = None;
        self.slots[1] = None;
        self.orbit.flags = flags;
        if !suppressed {
            self.orbit
                .from_camera(self.camera.position, self.target.position);
        }
    }

    pub fn run_with_orbit_scene(
        &mut self,
        input: &TickInput,
        scene: impl FnMut(u32, [f32; 3], [f32; 3]) -> io::Result<(f32, Option<[f32; 3]>)>,
    ) -> io::Result<CameraFrame> {
        if self.suspend != 0 {
            self.diagnostics.push(CameraDiagnostic::Suspended);
            let view = self.view()?;
            self.run_background(input);
            return self.project(view, input);
        }
        self.camera_target_capture(input);
        match self.mode {
            CameraMode::None => {}
            CameraMode::Rlh => {
                self.orbit.advance(input.sync_count);
                let target = self.target_world_object()?.world_position();
                self.camera.position = self.orbit.pose(target, scene)?;
            }
            CameraMode::Animation => self.camera_process_animation(input),
            CameraMode::Rail => match input.rail {
                Some(pose) => {
                    self.camera.position = pose.camera;
                    self.target.position = pose.target;
                }
                None => self.diagnostics.push(CameraDiagnostic::RailPoseUnavailable),
            },
            CameraMode::PointToPoint => self.camera_process_point_to_point(input.sync_count),
            CameraMode::CharacterPosition => self.camera_process_character_position(),
        }
        self.run_scalar_slots(input.sync_count);
        self.calc_system_camera_zoom(input);
        self.run_vibration(input.sync_count);
        // CameraProcess makes the camera and target matrices (27910C,
        // 279120) before CRadiSceneAfter::Run calls BackGroundProcess
        // (2C4C60, 2C4C6C), whose SetValues then store into the same nodes.
        // CCamera::Run's MakeCameraMatrix projects later (CCameraManager is
        // task level 8, CRadiSceneAfter 3) with those stores, while the
        // look-at matrix keeps CameraProcess's (+0x61 is already set).
        let view = self.view()?;
        self.run_background(input);
        self.project(view, input)
    }

    /// CameraProcess_CharaPos 278960, mode 5 (Command_51 mode 5, 2D7668..
    /// 2D76B0, stores only the mode byte, a zero +0x02 and frees slots 0/1).
    /// The camera object stands where the capture is: SetPosition (vcall
    /// +0x24, 2789A0) takes system+0x50, the capture's +0x10 position, and
    /// SetPosture (vcall +0x38, 2789B4) CQuaternion::FromMatrix (27897C) of
    /// system+0x90, the capture's +0x50 source matrix. Its +0x210 and +0x208
    /// are zeroed first (278988, 278990), so MakeMatrix builds the view from
    /// that posture alone. Both are read as the capture left them, with no
    /// rate between: a capture that did not run this Run holds the pose.
    /// FromMatrix divides only by a root that is at least 1 for a finite
    /// affine matrix (1E8744, 1E88A0), so no EE divide rule applies.
    fn camera_process_character_position(&mut self) {
        let posture = crate::dynamics::quaternion_from_matrix(&self.capture.matrix_50);
        self.look = CameraLook::Posture;
        self.camera_parent = None;
        let [x, y, z, _] = self.capture.position_10;
        self.camera.position = [x, y, z];
        // SetPosture 1AD8F0 stores the quaternion as given.
        self.camera.posture = Some(posture);
        self.camera.rebuild_basis();
    }

    /// BackGroundProcess 2721F8 on the objects at +0x14 and +0x10; what it
    /// stores carries into the next CameraProcess.
    fn run_background(&mut self, input: &TickInput) {
        if let Some([target, camera]) = input.background {
            target.apply(&mut self.target, None);
            camera.apply(&mut self.camera, Some(&mut self.lens));
        }
    }

    /// CameraProcess_Animation 278B00: each slot's object takes what the SAF
    /// entries bound to it store at the slot's frame (SetOneValue), then the
    /// frame advances (CAutoRateBase::Run). A nonzero SetOneValue return
    /// (278B8C) or a finished Run restarts the slot at frame 0 under bit
    /// 0x20, else releases it with its bit; mode 0 follows once bits 0xC0 are
    /// clear. An object no entry is bound to returns 0 and only counts frames.
    fn camera_process_animation(&mut self, input: &TickInput) {
        let Some(objects) = input.animation else {
            // 278B40: no background SAF, nothing runs.
            self.diagnostics
                .push(CameraDiagnostic::AnimationPoseUnavailable);
            return;
        };
        for (index, values) in objects.into_iter().enumerate() {
            let Some(rate) = self.slots[index].as_mut() else {
                continue;
            };
            // Slot +0x18 drives the target (+0x14), +0x1C the camera. The
            // camera object is the active CCamera (SelectCamera 27A2B4
            // installs it as gpCameraManager+0x94), so its lens fields are
            // this lens. The provider refuses lens entries on a target.
            if index == 0 {
                values.apply(&mut self.target, None);
            } else {
                values.apply(&mut self.camera, Some(&mut self.lens));
            }
            let live = values.loop_count == 0 && rate.run(input.sync_count);
            if live {
                continue;
            }
            if self.moving & 0x20 != 0 {
                rate.time = 0.0;
            } else {
                self.slots[index] = None;
                self.moving &= !(1u16 << (index + 6));
            }
        }
        if self.moving & 0xc0 == 0 {
            self.mode = CameraMode::None;
        }
    }

    /// PlayCameraAnimation 279DA0. Bit 0x40 plays slot +0x18 on the target
    /// object (+0x14), bit 0x80 slot +0x1C on the camera (+0x10); bit 0x20
    /// loops. A zero `end` takes `spans[slot]`, the largest GetAllFrameNumber
    /// of that object's bound controllers (-1 with none). A slot whose end
    /// does not pass `start` drops its bit (279FF8).
    pub fn play_camera_animation(
        &mut self,
        mode: u32,
        start: f32,
        end: f32,
        speed: f32,
        spans: [f32; 2],
    ) {
        let mut mode = mode;
        for (index, span) in spans.into_iter().enumerate() {
            let bit = 1u32 << (index + 6);
            if mode & bit == 0 {
                continue;
            }
            let last = if end == 0.0 { span } else { end };
            if last <= start {
                mode &= !bit;
                continue;
            }
            // 279F84..279FF0: the slot's CAutoRateBase is released (its
            // controller deleted) and reused as a bare frame counter.
            self.slots[index] = Some(CameraRate {
                controller: Controller {
                    linear: true,
                    lanes: 1,
                    points: Vec::new(),
                },
                time: start,
                speed,
                end: last,
            });
        }
        if mode & 0xc0 != 0 {
            self.mode = CameraMode::Animation;
            self.moving = mode as u16;
        }
    }

    /// The frame each mode-2 slot's object is sampled at this Run.
    #[must_use]
    pub fn animation_frames(&self) -> [Option<f32>; 2] {
        if self.mode != CameraMode::Animation || self.suspend != 0 {
            return [None; 2];
        }
        [0usize, 1].map(|index| self.slots[index].as_ref().map(CameraRate::time))
    }

    fn camera_process_point_to_point(&mut self, sync_count: f32) {
        for index in 0..2 {
            let Some(rate) = self.slots[index].as_mut() else {
                continue;
            };
            let live = rate.run(sync_count);
            let value = rate.value();
            if index == 0 {
                self.camera.position = value;
            } else {
                self.target.position = value;
            }
            if !live {
                self.slots[index] = None;
                self.moving &= !(1u16 << index);
            }
        }
        if self.moving & 3 == 0 {
            self.mode = CameraMode::None;
        }
    }

    fn run_scalar_slots(&mut self, sync_count: f32) {
        for index in 2..8usize {
            let Some(rate) = self.slots[index].as_mut() else {
                continue;
            };
            let live = rate.run(sync_count);
            let value = rate.value()[0];
            match index {
                2 => {
                    self.zoom_base = value;
                    self.lens.scale_258 = value;
                }
                3 => self.lens.scale_254 = value,
                4 => self.lens.roll_214 = value,
                5 => self.lens.angle_260 = value,
                6 => {
                    self.field_08 = value;
                    self.lens.field_250 = value.clamp(FIELD_250_FLOOR, FIELD_250_CEILING);
                }
                _ => {
                    self.field_0c = value;
                    self.lens.distance_244 = value;
                }
            }
            if !live {
                self.slots[index] = None;
            }
        }
    }

    fn camera_target_capture(&mut self, input: &TickInput) {
        // Native Capture291918 advances the offset only while capture life
        // is positive, before resolving its source object.
        if self.capture.life_0c > 0.0
            && let Some(rate) = self.capture_offset_rate.as_mut()
        {
            let live = rate.run(input.sync_count);
            let value = rate.value();
            self.capture.offset_20 = [value[0], value[1], value[2], 0.0];
            if !live {
                self.capture_offset_rate = None;
            }
        }
        if let Some(rate) = self.coefficient_rate.as_mut() {
            let live = rate.run(input.sync_count);
            self.target_coefficient = rate.value()[0];
            if !live {
                self.coefficient_rate = None;
            }
        }
        let captured = self.capture.capture(
            input.capture_source,
            input.sync_count,
            &mut self.diagnostics,
        );
        if captured && self.capture.flags_04 & 0x80 != 0 {
            // CameraTargetCapture278D68..278D98 -> SetPosture1AD8F0 writes
            // the target quaternion, retaining its independent scale/pivot.
            self.target.posture = Some(self.capture.posture_30);
            self.target.rebuild_basis();
        }
        let mut position = self.target.position;
        if captured && self.capture.flags_04 & 0x04 != 0 {
            let coefficient = self.target_coefficient;
            for (lane, slot) in position.iter_mut().enumerate() {
                let base = self.capture.position_10[lane];
                *slot = base + coefficient * (*slot - base);
            }
        }

        if position[1] < self.y_clamp[0] {
            position[1] = self.y_clamp[0];
        }
        if !matches!(
            position[1].partial_cmp(&self.y_clamp[1]),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        ) {
            position[1] = self.y_clamp[1];
        }
        self.target.position = position;
    }

    fn calc_system_camera_zoom(&mut self, input: &TickInput) {
        let aspect = system_aspect(input.screen[0], input.screen[1]);
        if input.display_mode == DisplayMode::FourThree {
            self.lens.scale_258 = self.zoom_base;
            self.lens.ratio_27c = aspect;
            return;
        }
        let half = self.lens.angle_260 / 2.0;
        let wide_half = widescreen_half_angle(half);

        let wide_tangent = libm::tanf(wide_half);
        let tangent = libm::tanf(half);

        self.lens.scale_258 = self.zoom_base * (tangent / wide_tangent);
        self.lens.ratio_27c = widescreen_aspect(aspect);
    }

    fn run_vibration(&mut self, sync_count: f32) {
        if !self.camera_vibration.is_empty() {
            self.camera.pivot = run_vibration_list(
                &mut self.camera_vibration,
                sync_count,
                &mut self.noise,
                &mut self.diagnostics,
            );
        }
        if !self.target_vibration.is_empty() {
            self.target.pivot = run_vibration_list(
                &mut self.target_vibration,
                sync_count,
                &mut self.noise,
                &mut self.diagnostics,
            );
        }
    }

    #[must_use]
    pub fn current_value(&self, kind: MoveKind) -> [f32; 3] {
        self.capture_value(kind)
    }

    fn capture_value(&self, kind: MoveKind) -> [f32; 3] {
        match kind {
            MoveKind::CameraPosition => self.camera.position,
            MoveKind::TargetPosition => self.target.position,
            MoveKind::ZoomBase => [self.zoom_base, 0.0, 0.0],
            MoveKind::Scale254 => [self.lens.scale_254, 0.0, 0.0],
            MoveKind::Roll => [self.lens.roll_214, 0.0, 0.0],
            MoveKind::Fov => [self.lens.angle_260, 0.0, 0.0],
            MoveKind::Field250 => [self.lens.field_250, 0.0, 0.0],
            MoveKind::Field244 => [self.lens.distance_244, 0.0, 0.0],
        }
    }

    fn snap(&mut self, kind: MoveKind, record: MoveRecord) {
        let value = record.value(kind);
        match kind {
            MoveKind::CameraPosition => self.camera.position = value,
            MoveKind::TargetPosition => self.target.position = value,
            MoveKind::ZoomBase => {
                self.zoom_base = value[0];
                self.lens.scale_258 = value[0];
            }
            MoveKind::Scale254 => self.lens.scale_254 = value[0],
            MoveKind::Roll => self.lens.roll_214 = value[0],
            MoveKind::Fov => self.lens.angle_260 = value[0],
            MoveKind::Field250 => {
                self.field_08 = value[0];
                self.lens.field_250 = value[0].clamp(FIELD_250_FLOOR, FIELD_250_CEILING);
            }
            MoveKind::Field244 => {
                self.field_0c = value[0];
                self.lens.distance_244 = value[0];
            }
        }
    }

    pub fn frame(&mut self, input: &TickInput) -> io::Result<CameraFrame> {
        let view = self.view()?;
        self.project(view, input)
    }

    /// CameraProcess's MakeMatrix (27910C/279120): the eye, the world of the
    /// camera's +0x210 object, and the look-at matrix CTargetObject::
    /// MakeMatrix 269910 builds with +0x214; with +0x210 at 0 (26992C), the
    /// camera's own CHierarchicalObject::MakeMatrix world (1CEB70..).
    fn view(&self) -> io::Result<CameraView> {
        let eye = self.camera_world_position()?;
        let roll = self.lens.roll_214;
        let object = match self.look {
            CameraLook::Target => self.target_world_object()?,
            CameraLook::Object(object) => object,
            CameraLook::Posture => {
                let own = self.camera.basis.ok_or_else(|| {
                    unsupported("a camera whose +0x210 is 0 has no qualified posture basis")
                })?;
                let parent = match self.camera_parent {
                    None => None,
                    Some(CameraParent::CurrentTarget) => Some(self.target_world_object()?),
                    Some(CameraParent::RetainedTarget(parent)) => Some(parent),
                };
                // A parent's +D0 times the camera's own (1CEBF0..1CEC04).
                let basis: [[f32; 3]; 3] = match parent {
                    None => own,
                    Some(parent) => {
                        let rows = parent.basis.ok_or_else(|| {
                            unsupported(
                                "camera hierarchy parent has no qualified rotation/scale basis",
                            )
                        })?;
                        std::array::from_fn(|row| {
                            std::array::from_fn(|column| {
                                (rows[row][0] * own[0][column] + rows[row][1] * own[1][column])
                                    + rows[row][2] * own[2][column]
                            })
                        })
                    }
                };
                let world: MatrixRows = std::array::from_fn(|row| match row {
                    0..=2 => [basis[row][0], basis[row][1], basis[row][2], eye[row]],
                    _ => [0.0, 0.0, 0.0, 1.0],
                });
                return Ok(CameraView {
                    eye,
                    target: std::array::from_fn(|row| eye[row] + basis[row][2]),
                    world,
                    roll,
                    looks_at: false,
                });
            }
        };
        let target = object.world_position();
        let world = look_at_world(eye, target, roll)?;
        Ok(CameraView {
            eye,
            target,
            world,
            roll,
            looks_at: true,
        })
    }

    /// CCamera::Run 1B4550: +0x244 from the two worlds (1B4594..1B4648) and
    /// MakeCameraMatrix's projection from the lens as it is by then.
    fn project(&mut self, view: CameraView, input: &TickInput) -> io::Result<CameraFrame> {
        let CameraView {
            eye,
            target,
            world,
            roll,
            looks_at,
        } = view;
        if self.lens.track_3de && looks_at {
            // 1B45D0..1B4610: sub.s camera +0x9C.. minus the target's.
            self.lens.distance_244 = length3(std::array::from_fn(|lane| {
                crate::fall_control::ee::sub(eye[lane], target[lane])
            }));
        }
        let tangent = libm::tanf(r5900::div_register(self.lens.angle_260, 2.0));
        if tangent == 0.0 {
            return Err(unsupported("camera half-angle has a zero tangent"));
        }
        // MakeCameraMatrix 1B4FD4..1B5024 is CalcProjectorDistance's sequence
        // (mul.s, sub.s, mul.s, div.s 2, tanf, div.s 1B501C rounding to
        // nearest), then +0x298 = +0x278 / 16 by div.s 1B5044.
        let scale_x = self.lens.calc_projector_distance();
        let scale_y = self.lens.ratio_27c * scale_x;
        let near_z = if self.lens.flag_3dd != 0 {
            r5900::div_register(scale_x, AUTO_NEAR_DIVISOR)
        } else {
            self.lens.viewport_290[2]
        };
        let mut viewport_290 = self.lens.viewport_290;
        viewport_290[2] = near_z;
        let _ = input;
        Ok(CameraFrame {
            world,
            eye,
            target,
            roll,
            ratio_27c: self.lens.ratio_27c,
            viewport_290,
            viewport_2a0: self.lens.viewport_2a0,
            scale_254: self.lens.scale_254,
            scale_258: self.lens.scale_258,
            angle_260: self.lens.angle_260,
            field_274: self.lens.field_274,
            flag_3dd: self.lens.flag_3dd,
            shake_3f0: self.lens.shake_3f0,
            shake_3f4: 0.0,
            scale_x,
            scale_y,
            near_z,
            centre_284: self.lens.centre_284,
            centre_288: self.lens.centre_288,
            depth_3cc: self.lens.depth_3cc,
            depth_3d0: self.lens.depth_3d0,
            context_3dc: self.lens.stored_3d8[4],
        })
    }
}

// ---------------------------------------------------------------------------
// Typed script requests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MoveSource(pub u8);

pub const MOVE_SOURCE_NAME_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MoveSourceNodeName {
    Operand([u8; MOVE_SOURCE_NAME_BYTES]),

    ScriptObjectName,

    CharacterRoot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MoveSourceNode {
    /// `Some` only for flags bit 0; `None` is `SCR_DATA+0x10`/`+0x12`, which
    /// the session substitutes from its own slot defaults before it resolves
    /// the abstraction.
    pub character: Option<(u32, u32)>,
    pub name: MoveSourceNodeName,
}

/// Command_54's object sources (jump table 372C80).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MoveSourceObject {
    /// Sources 0/1 (2D6948): GetCameraObject / GetCameraTargetObject.
    Scene { selector: u8, cut: u32 },
    /// Source 4 (2D6BF0): a background object; `CharacterRoot` is "Root".
    MapObject(MoveSourceNodeName),
    /// Source 5 (2D6D48): a GetAbstractionStandPosNumber code.
    Stand(u32),
}

/// One decoded camera command.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CameraRequest {
    SelectCamera {
        selector: u32,
        cut: u32,
    },

    SetCameraTarget {
        selector: u32,
        cut: u32,
    },

    HardCut,

    ClearMode,

    RlhMode {
        flags: u32,
        suppressed: bool,
    },
    OrbitTransform {
        frames: u16,
        relative: bool,
        yaw: Option<f32>,
        radius: Option<f32>,
        height: Option<f32>,
        distance: Option<f32>,
    },
    OrbitLimits([f32; 3]),
    OrbitCollisionHeight(f32),

    MoveRail {
        restart: bool,
        duration: f32,
    },

    CharacterPositionMode,

    BindCameraTarget(bool),

    SetCameraPosition([f32; 3]),

    SetTargetPosition([f32; 3]),

    PlayAnimation {
        mode: u8,
        values: [f32; 3],
    },

    MoveCamera {
        kind: MoveKind,
        flags: MoveFlags,
        offset_mode: u8,
        source: MoveSource,
        frames: u16,
        offset: Option<[f32; 3]>,
        destination: Option<[f32; 3]>,

        node: Option<MoveSourceNode>,
        /// Sources 0, 1, 4 and 5: the object the session resolves.
        object: Option<MoveSourceObject>,
    },

    CaptureTarget {
        coefficient: f32,
        character: u16,
        variant: u16,
        /// The captured node: inline, the script's default object name (the
        /// session resolves it), or the character root.
        node: MoveSourceNodeName,
    },

    CaptureOffset {
        offset: [f32; 3],
        rotate: bool,
    },

    CapturePosture {
        euler: [f32; 3],
        alternate_product: bool,
    },

    CaptureCoefficient {
        coefficient: f32,
        duration: f32,
    },

    CaptureYClamp {
        low: f32,
        high: f32,
    },

    MoveCurrent {
        kind: MoveKind,
        flags: MoveFlags,
        records: Vec<MoveRecord>,
    },

    Vibration {
        camera: bool,
        target: bool,
        attribute: u32,
        values: [f32; 7],
    },

    VibrationClear {
        camera: bool,
        target: bool,
    },

    Animate {
        kind: MoveKind,
        flags: MoveFlags,
        first: f32,
        second: f32,
        frames: f32,
    },

    PlayFogColourAnim {
        flags: u32,
        duration: f32,
        /// `None` when `arg & 8` is clear: the fade starts at the colour the
        /// camera already holds.
        from: Option<[f32; 3]>,
        to: [f32; 3],
    },

    Flags {
        bit0: bool,
        bit1: bool,
        bit2: bool,
    },
}

#[must_use]
pub fn script_colour(word: u32) -> [f32; 3] {
    std::array::from_fn(|lane| f32::from((word >> (8 * lane)) as u8) * SCRIPT_COLOUR_SCALE)
}

fn float(command: &DecodedCommand, index: usize) -> io::Result<f32> {
    Ok(f32::from_bits(command.word(index)?))
}

/// The compiler's float-to-unsigned: truncating `cvt.w.s` below 2^31, else
/// `cvt.w.s` of the value less 2^31 with bit 31 set.
fn float_to_unsigned(value: f32) -> u32 {
    const BIAS: f32 = 2_147_483_648.0;
    if BIAS <= value {
        (r5900::sub(value, BIAS) as i32 as u32) | 0x8000_0000
    } else {
        value as i32 as u32
    }
}

/// Sixteen inline name bytes: four little-endian words from `index`.
fn inline_name(command: &DecodedCommand, index: usize) -> io::Result<[u8; MOVE_SOURCE_NAME_BYTES]> {
    let mut name = [0u8; MOVE_SOURCE_NAME_BYTES];
    for (word, chunk) in name.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&command.word(index + word)?.to_le_bytes());
    }
    Ok(name)
}

pub fn decode_camera_command(
    command: &DecodedCommand,
    diagnostics: &mut Vec<CameraDiagnostic>,
) -> io::Result<Vec<CameraRequest>> {
    let argument = u32::from(command.argument);
    let mut requests = Vec::new();
    match command.opcode {
        0x50 => {
            let word = command.word(0)?;
            let camera_cut = word & 0xffff;
            let target_cut = word >> 16;
            if camera_cut != 0xffff {
                requests.push(CameraRequest::SelectCamera {
                    selector: argument & 3,
                    cut: camera_cut,
                });
            }
            if target_cut != 0xffff {
                requests.push(CameraRequest::SetCameraTarget {
                    selector: (argument >> 2) & 3,
                    cut: target_cut,
                });
            }
            requests.push(CameraRequest::HardCut);
        }
        0x51 => {
            let mode = (argument & 0xf) as u8;
            match mode {
                0 => requests.push(CameraRequest::ClearMode),
                1 => {
                    let mut flags = 0u32;
                    if argument & 0x10 != 0 {
                        flags |= 1;
                    }
                    if argument & 0x20 != 0 {
                        flags |= 2;
                    }
                    if argument & 0x40 != 0 {
                        flags |= 0x8000_0000;
                    }
                    requests.push(CameraRequest::RlhMode {
                        flags,
                        suppressed: (argument >> 7) & 1 != 0,
                    });
                }
                3 => requests.push(CameraRequest::MoveRail {
                    restart: (argument >> 4) & 1 != 0,
                    duration: float(command, 0)?,
                }),
                5 => requests.push(CameraRequest::CharacterPositionMode),
                14 => requests.push(CameraRequest::BindCameraTarget(true)),
                15 => requests.push(CameraRequest::BindCameraTarget(false)),
                2 | 4 => {
                    // 2D76C0: modes 2 and 4 return -1 before SetInstantMode
                    // and the 0x1502 instant bit.
                    diagnostics.push(CameraDiagnostic::SetModeRefused(mode));
                    return Ok(requests);
                }
                _ => diagnostics.push(CameraDiagnostic::CommandModeInert { opcode: 0x51, mode }),
            }
            requests.push(CameraRequest::HardCut);
        }
        0x52 => {
            let mut cursor = 0usize;
            let mut dirty = false;
            match argument & 3 {
                1 => {
                    let triple = [
                        float(command, cursor)?,
                        float(command, cursor + 1)?,
                        float(command, cursor + 2)?,
                    ];
                    cursor += 3;
                    requests.push(CameraRequest::SetCameraPosition(triple));
                    dirty = true;
                }
                2 => {
                    let word = command.word(cursor)?;
                    cursor += 1;
                    let frames = (word >> 16) as u16;
                    let mut values = [None; 4];
                    for (slot, bit) in values.iter_mut().zip([1, 4, 8, 16]) {
                        if word & bit != 0 {
                            *slot = Some(float(command, cursor)?);
                            cursor += 1;
                        }
                    }
                    requests.push(CameraRequest::OrbitTransform {
                        frames,
                        relative: word & 2 != 0,
                        yaw: values[0],
                        radius: values[1],
                        height: values[2],
                        distance: values[3],
                    });
                    dirty |= frames == 0 && word & 0x1d != 0;
                }
                _ => {}
            }
            if argument & 4 != 0 {
                let triple = [
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?,
                ];
                requests.push(CameraRequest::SetTargetPosition(triple));
                cursor += 3;
                dirty = true;
            }
            if argument & 8 != 0 {
                requests.push(CameraRequest::OrbitCollisionHeight(float(command, cursor)?));
                cursor += 1;
            }
            if argument & 16 != 0 {
                requests.push(CameraRequest::OrbitLimits([
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?.abs(),
                ]));
            }
            if dirty {
                requests.push(CameraRequest::HardCut);
            }
        }
        0x53 => {
            let mut cursor = 0usize;
            let mut values = [0.0f32, 0.0, 1.0];
            for (bit, slot) in values.iter_mut().enumerate() {
                if argument & (1 << bit) != 0 {
                    *slot = float(command, cursor)?;
                    cursor += 1;
                }
            }
            requests.push(CameraRequest::PlayAnimation {
                mode: (argument & 0xe0) as u8,
                values,
            });
        }
        0x54 => {
            // 2D68A0..2D68E4: the compiler's float-to-unsigned (cvt.w.s, or
            // cvt.w.s of value - 2^31 with bit 31 set), stored as a halfword.
            let frames = float_to_unsigned(float(command, 0)?) as u16;
            let offset_mode = ((argument >> 2) & 3) as u8;
            let mut cursor = 1usize;

            let offset = if offset_mode == 0 {
                None
            } else {
                let values = [
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?,
                ];
                cursor += 3;
                Some(values)
            };
            let Some(kind) = MoveKind::from_index(argument & 1) else {
                return Err(unsupported("opcode 0x54 kind out of range"));
            };
            let source = MoveSource(((argument >> 5) & 7) as u8);

            let mut node = None;
            let mut object = None;
            let destination = if source.0 <= 1 {
                // 2D6948: one word; GetCameraObject (0) or
                // GetCameraTargetObject (1) with selector (word >> 16) & 3 and
                // cut lo16.
                let word = command.word(cursor)?;
                object = Some(MoveSourceObject::Scene {
                    selector: ((word >> 16) & 3) as u8,
                    cut: word & 0xffff,
                });
                None
            } else if source.0 == 2 {
                let values = [
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?,
                ];
                Some(values)
            } else if source.0 == 4 {
                // 2D6BF0: word & 3 names a background object (1 inline, 2 the
                // script's default name); null searches "Root".
                let word = command.word(cursor)?;
                let name = match word & 3 {
                    1 => MoveSourceNodeName::Operand(inline_name(command, cursor + 1)?),
                    2 => MoveSourceNodeName::ScriptObjectName,
                    _ => MoveSourceNodeName::CharacterRoot,
                };
                object = Some(MoveSourceObject::MapObject(name));
                None
            } else if source.0 == 5 {
                // 2D6D48: GetAbstractionStandPosNumber's code.
                object = Some(MoveSourceObject::Stand(command.word(cursor)?));
                None
            } else if source.0 == 3 {
                let word = command.word(cursor)?;
                cursor += 1;
                let character = if word & 1 != 0 {
                    let packed = command.word(cursor)?;
                    cursor += 1;
                    Some((packed & 0xFFFF, (packed >> 16) & 0xFF))
                } else {
                    None
                };
                let name = match (word >> 1) & 3 {
                    1 => {
                        let mut bytes = [0u8; MOVE_SOURCE_NAME_BYTES];
                        for (index, slot) in bytes.iter_mut().enumerate() {
                            let word = index / 4;
                            let byte = index % 4;
                            let Ok(value) = command.word(cursor + word) else {
                                break;
                            };
                            *slot = ((value >> (8 * byte)) & 0xFF) as u8;
                        }
                        MoveSourceNodeName::Operand(bytes)
                    }

                    2 => MoveSourceNodeName::ScriptObjectName,

                    _ => MoveSourceNodeName::CharacterRoot,
                };
                node = Some(MoveSourceNode { character, name });
                None
            } else {
                // 2D6920: sources 6 and 7 skip the six-row table 372C80 and
                // move to an uninitialised stack vector; no move is ported.
                diagnostics.push(CameraDiagnostic::MoveSourceUnresolved(source.0));
                return Ok(requests);
            };
            requests.push(CameraRequest::MoveCamera {
                kind,
                flags: MoveFlags(((argument >> 1) & 1) << 1),
                offset_mode,
                source,
                frames,
                offset,
                destination,
                node,
                object,
            });
        }
        0x55 => {
            let flags = command.word(0)?;
            let mut cursor = 1usize;
            if flags & 1 == 0 {
                let coefficient = float(command, cursor)?;
                cursor += 1;
                let (character, variant) = if coefficient != 0.0 && argument & 1 != 0 {
                    let word = command.word(cursor)?;
                    cursor += 1;
                    (word as u16, ((word >> 16) & 0xff) as u16)
                } else {
                    (0, 0)
                };
                // 2D6498..2D64E4: name mode 1 is inline, mode 2 the script's
                // default object name; SetTargetCharacter keeps either.
                let node = match (argument >> 1) & 3 {
                    1 if coefficient != 0.0 => {
                        let name = inline_name(command, cursor)?;
                        cursor += 4;
                        MoveSourceNodeName::Operand(name)
                    }
                    2 if coefficient != 0.0 => MoveSourceNodeName::ScriptObjectName,
                    _ => MoveSourceNodeName::CharacterRoot,
                };
                requests.push(CameraRequest::CaptureTarget {
                    coefficient,
                    character,
                    variant,
                    node,
                });
            }
            if flags & 2 != 0 {
                let offset = [
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?,
                ];
                cursor += 3;
                requests.push(CameraRequest::CaptureOffset {
                    offset,
                    rotate: flags & 4 != 0,
                });
            }
            if flags & 8 != 0 {
                let euler = [
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?,
                ];
                cursor += 3;
                requests.push(CameraRequest::CapturePosture {
                    euler,
                    alternate_product: argument & 0x20 != 0,
                });
            }
            if flags & 0x10 != 0 {
                let word = command.word(cursor)?;
                cursor += 1;
                requests.push(CameraRequest::CaptureCoefficient {
                    coefficient: f32::from(word as u16) / 100.0,
                    duration: f32::from((word >> 16) as u16),
                });
            }
            if flags & 0x20 != 0 {
                requests.push(CameraRequest::CaptureYClamp {
                    low: float(command, cursor)?,
                    high: float(command, cursor + 1)?,
                });
            }
        }
        0x56 => {
            let Some(kind) = MoveKind::from_index(argument >> 4) else {
                return Err(unsupported("opcode 0x56 kind out of range"));
            };
            let mut records = Vec::new();
            let count = command.operands.len() / 2;
            for index in 0..count {
                records.push(MoveRecord::from_words(
                    command.word(index * 2)?,
                    command.word(index * 2 + 1)?,
                ));
            }
            requests.push(CameraRequest::MoveCurrent {
                kind,
                flags: MoveFlags(argument & 0xf),
                records,
            });
        }
        0x57 => {
            let mut values = [0.0f32; 7];
            for (index, slot) in values.iter_mut().enumerate() {
                *slot = float(command, index + 1)?;
            }
            requests.push(CameraRequest::Vibration {
                camera: argument & 1 != 0,
                target: argument & 2 != 0,
                attribute: command.word(0)?,
                values,
            });
        }
        0x58 => requests.push(CameraRequest::VibrationClear {
            camera: argument & 1 != 0,
            target: argument & 2 != 0,
        }),
        0x59 if argument >> 4 == 14 => {
            let mut cursor = 0usize;
            let from = if argument & 8 != 0 {
                let value = script_colour(command.word(cursor)?);
                cursor += 1;
                Some(value)
            } else {
                None
            };
            requests.push(CameraRequest::PlayFogColourAnim {
                flags: (argument >> 1) & 1,
                duration: float(command, cursor + 1)?,
                from,
                to: script_colour(command.word(cursor)?),
            });
        }
        0x59 => {
            let mode = argument >> 4;
            match MoveKind::from_index(mode) {
                Some(kind) => {
                    let mut cursor = 0usize;
                    let first = if argument & 8 != 0 {
                        let value = float(command, cursor)?;
                        cursor += 1;
                        value
                    } else {
                        -1.0
                    };
                    requests.push(CameraRequest::Animate {
                        kind,
                        flags: MoveFlags(argument & 0xf),
                        first,
                        second: float(command, cursor)?,
                        frames: float(command, cursor + 1)?,
                    });
                }
                None => diagnostics.push(CameraDiagnostic::CommandModeInert {
                    opcode: 0x59,
                    mode: mode as u8,
                }),
            }
        }
        0x5a => requests.push(CameraRequest::Flags {
            bit0: argument & 1 != 0,
            bit1: (argument >> 1) & 1 != 0,
            bit2: (argument >> 2) & 1 != 0,
        }),
        opcode => diagnostics.push(CameraDiagnostic::CommandUnmodelled {
            opcode,
            argument: command.argument,
        }),
    }
    Ok(requests)
}

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/sc12_rail_tests.rs"]
mod sc12_rail_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/scene_parent_tests.rs"]
mod scene_parent_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/vibration_tests.rs"]
mod vibration_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/character_position_tests.rs"]
mod character_position_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/projector_sync_tests.rs"]
mod projector_sync_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/ee_libm_tests.rs"]
mod ee_libm_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/ee_rounding_tests.rs"]
mod ee_rounding_tests;
