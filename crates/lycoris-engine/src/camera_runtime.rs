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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraDiagnostic {
    RlhCameraUnported,

    RailPoseUnavailable,

    AnimationPoseUnavailable,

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

fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let squared = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    let scale = 1.0 / squared.sqrt();
    [v[0] * scale, v[1] * scale, v[2] * scale]
}

fn length3(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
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
    let direction = subtract(target, eye);
    if !length3(direction).is_finite() || length3(direction) == 0.0 {
        return Err(unsupported(
            "camera eye and target coincide; MakeLookAtMatrix would divide by zero",
        ));
    }
    let forward = normalize3(direction);
    let up = if forward[1].abs() <= UP_HINT_LIMIT {
        [0.0, -1.0, 0.0]
    } else {
        [0.0, 0.0, forward[1]]
    };
    let right = normalize3(cross(direction, up));
    let down = cross(forward, right);
    let (right, down) = if roll == 0.0 {
        (right, down)
    } else {
        let [cosine, sine] = crate::head_look::precious_sincos(roll)?;
        (
            std::array::from_fn(|i| cosine * right[i] - sine * down[i]),
            std::array::from_fn(|i| sine * right[i] + cosine * down[i]),
        )
    };
    Ok([
        [right[0], down[0], forward[0], eye[0]],
        [right[1], down[1], forward[1], eye[1]],
        [right[2], down[2], forward[2], eye[2]],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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
    let count = points.len();
    let mut first = 0;
    let mut limit = count;
    let virtual_first = if ease_in {
        3.0 * (points[0].value[0] - points[1].value[0]) + points[2].value[0]
    } else {
        points[0].tangent_in = [0.0; 3];
        points[0].tangent_out = [0.0; 3];
        first = 1;
        0.0
    };
    let virtual_last = if ease_out {
        3.0 * (points[count - 1].value[0] - points[count - 2].value[0]) + points[count - 3].value[0]
    } else {
        points[count - 1].tangent_in = [0.0; 3];
        points[count - 1].tangent_out = [0.0; 3];
        limit = count - 1;
        0.0
    };
    for index in first..limit {
        let (before, after) = if index == 0 {
            (
                points[0].value[0] - virtual_first,
                points[1].value[0] - points[0].value[0],
            )
        } else if index == count - 1 {
            (
                points[index].value[0] - points[index - 1].value[0],
                virtual_last - points[index].value[0],
            )
        } else {
            (
                points[index].value[0] - points[index - 1].value[0],
                points[index + 1].value[0] - points[index].value[0],
            )
        };
        let tangent = if before == 0.0 || after == 0.0 {
            0.0
        } else {
            (before * before + after * after) / (before + after)
        };
        points[index].tangent_in[0] = tangent;
        points[index].tangent_out[0] = tangent;
    }
}

pub fn calc_tangent_vector(points: &mut [ControlPoint], ease_in: bool, ease_out: bool) {
    if points.len() < 3 {
        return;
    }
    let count = points.len();
    let mut first = 0;
    let mut limit = count;
    let mut virtual_first = [0.0f32; 3];
    let mut virtual_last = [0.0f32; 3];
    if ease_in {
        for (lane, slot) in virtual_first.iter_mut().enumerate() {
            *slot = 3.0 * (points[0].value[lane] - points[1].value[lane]) + points[2].value[lane];
        }
    } else {
        points[0].tangent_in = [0.0; 3];
        points[0].tangent_out = [0.0; 3];
        first = 1;
    }
    if ease_out {
        for (lane, slot) in virtual_last.iter_mut().enumerate() {
            *slot = 3.0 * (points[count - 1].value[lane] - points[count - 2].value[lane])
                + points[count - 3].value[lane];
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
        let before_squared = before[0] * before[0] + before[1] * before[1] + before[2] * before[2];
        let after_squared = after[0] * after[0] + after[1] * after[1] + after[2] * after[2];
        let mut tangent = [0.0f32; 3];
        if before_squared != 0.0 && after_squared != 0.0 {
            let before_length = before_squared.sqrt();
            let after_length = after_squared.sqrt();
            let divisor = before_length + after_length;
            for lane in 0..3 {
                tangent[lane] =
                    (before[lane] * after_length + after[lane] * before_length) / divisor;
            }
        }
        points[index].tangent_in = tangent;
        points[index].tangent_out = tangent;
    }
}

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapturedObject {
    pub world: MatrixRows,
    pub ground_height: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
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
        }
    }
}

impl CharacterCapture {
    pub fn reset(&mut self) {
        *self = Self::default();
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
        let Some(source) = source else {
            diagnostics.push(CameraDiagnostic::CaptureSourceUnavailable);
            return false;
        };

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
        self.flags_05 |= 0x10;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneObject {
    pub position: [f32; 3],
    pub pivot: [f32; 4],
    /// Native +D0 rotation/scale, without this object's pivot. A position-only
    /// provider does not qualify this basis for use as a hierarchy parent.
    pub basis: Option<[[f32; 3]; 3]>,
    /// Native +40 scale retained when SetPosture replaces only +30.
    pub scale: [f32; 3],
}

impl Default for SceneObject {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            pivot: [0.0, 0.0, 0.0, 1.0],
            basis: Some([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            scale: [1.0; 3],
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

    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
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
    }
}

/// Command51 retains an object pointer. Retargeting +14 changes the look-at
/// object, while +208 keeps the former object until an explicit parent write.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CameraParent {
    CurrentTarget,
    RetainedTarget(SceneObject),
}

#[derive(Debug, Clone, Copy, PartialEq)]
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
}

#[derive(Debug, Clone, Copy, PartialEq)]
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

    /// `div.s`: the exact quotient truncated toward zero.
    ///
    /// The `f64` quotient is itself rounded, so the narrowing is corrected
    /// against the residual `a - q * b`, which is exact in `f64` (the product
    /// needs 48 bits and the subtraction cancels).
    #[must_use]
    pub fn div(a: f32, b: f32) -> f32 {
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

    /// `add.s`: the exact sum truncated toward zero.
    ///
    /// The exact sum of two `f32`s does not always fit an `f64`, so it is held
    /// as the unevaluated pair `(hi, lo)` of Knuth's 2Sum — `hi + lo` is the
    /// sum with no rounding left. `hi` alone already agrees with the exact sum
    /// to 53 bits, far finer than an `f32` step, so `lo` can only matter when
    /// `hi` lands exactly on an `f32` and points the wrong way; that is the one
    /// case corrected below.
    #[must_use]
    pub fn add(a: f32, b: f32) -> f32 {
        let (a64, b64) = (f64::from(a), f64::from(b));
        let hi = a64 + b64;
        // 2Sum: exact for any two finite `f64`s that do not overflow.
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

    /// One exact `f64` narrowed to `f32` toward zero.
    fn chop(exact: f64) -> f32 {
        let nearest = exact as f32;
        if nearest.is_finite() && f64::from(nearest).abs() > exact.abs() {
            toward_zero(nearest)
        } else {
            nearest
        }
    }
}

pub mod libm {
    use super::r5900;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PosePair {
    pub camera: [f32; 3],
    pub target: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickInput {
    pub sync_count: f32,

    pub screen: [i16; 2],
    pub display_mode: DisplayMode,

    pub capture_source: Option<CapturedObject>,
    /// Mode 3.
    pub rail: Option<PosePair>,
    /// Mode 2.
    pub animation: Option<PosePair>,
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
#[derive(Debug, Clone, Copy, PartialEq)]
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
}

// ---------------------------------------------------------------------------
// The system
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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

#[derive(Debug, Clone, PartialEq)]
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
    #[must_use]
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
            Some(CameraParent::CurrentTarget) => self.target.transform_child(local),
            Some(CameraParent::RetainedTarget(parent)) => parent.transform_child(local),
        }
    }

    /// USA Command51 modes14/15 at 2D76C8/2D76E8. This does not rewrite local
    /// positions, release animation controllers, or alter the camera mode.
    pub fn bind_camera_target(&mut self, bind: bool) -> io::Result<()> {
        if bind {
            self.target.transform_child(self.camera.world_position())?;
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

    pub fn move_camera_rail(&mut self, started: bool, duration: f32) -> io::Result<()> {
        if !duration.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native rail start has an unqualified nonfinite duration",
            ));
        }
        if started {
            self.release_rail_interpolator();
            self.rail_busy = duration != 0.0;
            self.mode = CameraMode::Rail;
            self.moving = 0;
            self.slots[0] = None;
            self.slots[1] = None;
        }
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
            return self.frame(input);
        }
        self.camera_target_capture(input);
        match self.mode {
            CameraMode::None => {}
            CameraMode::Rlh => {
                self.orbit.advance(input.sync_count);
                self.camera.position = self.orbit.pose(self.target.world_position(), scene)?;
            }
            CameraMode::Animation => match input.animation {
                Some(pose) => {
                    self.camera.position = pose.camera;
                    self.target.position = pose.target;
                }
                None => self
                    .diagnostics
                    .push(CameraDiagnostic::AnimationPoseUnavailable),
            },
            CameraMode::Rail => match input.rail {
                Some(pose) => {
                    self.camera.position = pose.camera;
                    self.target.position = pose.target;
                }
                None => self.diagnostics.push(CameraDiagnostic::RailPoseUnavailable),
            },
            CameraMode::PointToPoint => self.camera_process_point_to_point(input.sync_count),
            CameraMode::CharacterPosition => self
                .diagnostics
                .push(CameraDiagnostic::CharacterPositionModeUnported),
        }
        self.run_scalar_slots(input.sync_count);
        self.calc_system_camera_zoom(input);
        self.run_vibration(input.sync_count);
        self.frame(input)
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
            let matrix = crate::dynamics::quaternion_rows(self.capture.posture_30, [0.0; 3]);
            self.target.basis = Some(std::array::from_fn(|row| {
                std::array::from_fn(|column| matrix[row][column] * self.target.scale[column])
            }));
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
        let eye = self.camera_world_position()?;
        let target = self.target.world_position();
        if self.lens.track_3de {
            self.lens.distance_244 = length3(subtract(target, eye));
        }
        let world = look_at_world(eye, target, self.lens.roll_214)?;
        let half_span = (self.lens.viewport_2a0[0] - self.lens.viewport_290[0]) / 2.0;
        let tangent = (self.lens.angle_260 / 2.0).tan();
        if tangent == 0.0 {
            return Err(unsupported("camera half-angle has a zero tangent"));
        }
        let scale_x = ((self.lens.scale_258 * self.lens.scale_254) * half_span) / tangent;
        let scale_y = self.lens.ratio_27c * scale_x;
        let near_z = if self.lens.flag_3dd != 0 {
            scale_x / AUTO_NEAR_DIVISOR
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
            roll: self.lens.roll_214,
            ratio_27c: self.lens.ratio_27c,
            viewport_290,
            viewport_2a0: self.lens.viewport_2a0,
            scale_254: self.lens.scale_254,
            scale_258: self.lens.scale_258,
            angle_260: self.lens.angle_260,
            field_274: self.lens.field_274,
            flag_3dd: self.lens.flag_3dd,
            shake_3f0: 0.0,
            shake_3f4: 0.0,
            scale_x,
            scale_y,
            near_z,
        })
    }
}

// ---------------------------------------------------------------------------
// Typed script requests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveSource(pub u8);

pub const MOVE_SOURCE_NAME_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveSourceNodeName {
    Operand([u8; MOVE_SOURCE_NAME_BYTES]),

    ScriptObjectName,

    CharacterRoot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveSourceNode {
    /// `Some` only for flags bit 0; `None` is `SCR_DATA+0x10`/`+0x12`, which
    /// the session substitutes from its own slot defaults before it resolves
    /// the abstraction.
    pub character: Option<(u32, u32)>,
    pub name: MoveSourceNodeName,
}

/// One decoded camera command.
#[derive(Debug, Clone, PartialEq)]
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
    },

    CaptureTarget {
        coefficient: f32,
        character: u16,
        variant: u16,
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
                2 | 4 => diagnostics.push(CameraDiagnostic::SetModeRefused(mode)),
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
            let frames = float(command, 0)? as u32 as u16;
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
            let destination = if source.0 == 2 {
                let values = [
                    float(command, cursor)?,
                    float(command, cursor + 1)?,
                    float(command, cursor + 2)?,
                ];
                Some(values)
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
                diagnostics.push(CameraDiagnostic::MoveSourceUnresolved(source.0));
                None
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
                if coefficient != 0.0 && (argument >> 1) & 3 == 1 {
                    cursor += 4;
                }
                requests.push(CameraRequest::CaptureTarget {
                    coefficient,
                    character,
                    variant,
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
