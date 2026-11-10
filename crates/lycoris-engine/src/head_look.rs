#![allow(clippy::neg_cmp_op_on_partial_ord)]
use std::io;

const PI: f32 = f32::from_bits(0x4049_0fdb);
const TWO_PI: f32 = f32::from_bits(0x40c9_0fdb);
const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);

pub const EASE_FRAMES: f32 = 15.0;

pub const RETARGET_EPSILON: f32 = f32::from_bits(0x3c23_d70a);

pub const YAW_ACCEPT: f32 = f32::from_bits(0x4032_b8c2);

pub const MAX_JOINTS: usize = 7;

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

// ---------------------------------------------------------------------------
// mathfunc.cpp
// ---------------------------------------------------------------------------

fn precious_polynomial(reduced: f32) -> f32 {
    use crate::camera_runtime::r5900::{add, mul};
    let square = mul(reduced, reduced);
    let mut value = add(
        mul(square, f32::from_bits(0x2f2e_c9d3)),
        f32::from_bits(0xb2d7_2f34),
    );
    for bits in [
        0x3638_ef1b,
        0xb950_0d01,
        0x3c08_8889,
        0xbe2a_aaab,
        0x3f80_0000,
    ] {
        value = add(mul(value, square), f32::from_bits(bits));
    }
    value
}

/// The shared `pi` range reduction: `trunc(x/pi)` and quotient parity.
fn reduce(input: f32) -> io::Result<(f32, i32)> {
    let quotient = input * f32::from_bits(0x3ea2_f983);
    if !quotient.is_finite() || !(-2147483648.0..2147483648.0).contains(&quotient) {
        return Err(unsupported("unsupported head-look trigonometry range"));
    }
    let integer = quotient as i32;
    Ok((input - (integer as f32) * PI, integer))
}

fn fast_sin(angle: f32) -> io::Result<f32> {
    let (reduced, integer) = reduce(angle)?;
    let square = reduced * reduced;
    let mut value = square * f32::from_bits(0x3638_ef1b) + f32::from_bits(0xb950_0d01);
    for bits in [0x3c08_8889, 0xbe2a_aaab, 0x3f80_0000] {
        value = value * square + f32::from_bits(bits);
    }
    let signed = if integer & 1 == 0 { reduced } else { -reduced };
    let result = value * signed;
    if !result.is_finite() {
        return Err(unsupported("unsupported head-look sine result"));
    }
    Ok(result)
}

fn fast_cos(angle: f32) -> io::Result<f32> {
    fast_sin(HALF_PI - angle)
}

pub fn precious_sincos(angle: f32) -> io::Result<[f32; 2]> {
    use crate::camera_runtime::r5900::{mul, sub};

    let mut result = [0.; 2];
    for (output, input) in result.iter_mut().zip([sub(HALF_PI, angle), angle]) {
        let quotient = mul(input, f32::from_bits(0x3ea2_f983));
        if !quotient.is_finite() || !(-2147483648.0..2147483648.0).contains(&quotient) {
            return Err(unsupported("unsupported head-look trigonometry range"));
        }
        let integer = quotient as i32;
        let reduced = sub(input, mul(integer as f32, PI));
        let signed = if integer & 1 == 0 { reduced } else { -reduced };
        *output = mul(precious_polynomial(reduced), signed);
        if !output.is_finite() {
            return Err(unsupported("unsupported head-look sincos result"));
        }
    }
    Ok(result)
}

fn quaternion_multiply(q: [f32; 4], r: [f32; 4]) -> [f32; 4] {
    [
        r[0] * q[3] + q[0] * r[3] + (q[1] * r[2] - q[2] * r[1]),
        r[1] * q[3] + q[1] * r[3] + (q[2] * r[0] - q[0] * r[2]),
        r[2] * q[3] + q[2] * r[3] + (q[0] * r[1] - q[1] * r[0]),
        ((q[3] * r[3] - q[2] * r[2]) - q[1] * r[1]) - q[0] * r[0],
    ]
}

fn quaternion_normalize(q: [f32; 4]) -> io::Result<[f32; 4]> {
    let square = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if !(square > 0.) || !square.is_finite() {
        return Err(unsupported("head-look quaternion has no length"));
    }
    let scale = 1.0 / square.sqrt();
    Ok([q[0] * scale, q[1] * scale, q[2] * scale, q[3] * scale])
}

fn make_matrix_column1(q: [f32; 4]) -> [f32; 3] {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let two = 2.0f32;
    let (two_x, two_y, two_w) = (two * x, two * y, two * w);
    let (ww, xx, yy, zz) = (w * w, x * x, y * y, z * z);
    [
        two_x * y + two_w * z,
        (yy + (ww - xx)) - zz,
        two_y * z - two_w * x,
    ]
}

pub mod eye {

    pub const FULL_U: f32 = 6.0;

    pub const FULL_V: f32 = 3.0;

    pub const INPUT_SCALE: f32 = 100.0;

    pub const QUADRANT: f32 = 64.0;

    pub const TEXEL_RECIPROCAL: f32 = f32::from_bits(0x3c00_0000);

    pub const GAZE_PITCH_LIMIT: f32 = f32::from_bits(0x3e86_0a92);

    pub const GAZE_YAW_LIMIT: f32 = f32::from_bits(0x3f06_0a92);

    pub const GAZE_RATE: f32 = 25.0;

    pub const IDLE_RATE: f32 = 10.0;

    pub const EYE_OBJECT_NAME: &[u8] = b"MorphObject";

    pub trait EyeRandom {
        fn draw(&mut self) -> u32;

        fn range(&mut self, low: i32, high: i32) -> i32 {
            if low == high {
                return low;
            }
            let span = high.wrapping_sub(low).unsigned_abs();
            let word = self.draw();
            low.wrapping_add((word % span) as i32)
        }
    }

    impl EyeRandom for crate::rng::EngineRandom {
        fn draw(&mut self) -> u32 {
            crate::rng::EngineRandom::draw(self)
        }
    }

    /// What one [`EyeControl::process`] could not do.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub enum EyeDiagnostic {
        AutomaticTypeNeedsRandom { kind: u8 },

        EyeBallNumberOutOfRange { number: u8 },

        NotBoundToPolygonObject,
    }

    #[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct EyeUvOutput {
        pub object: crate::animation_colour::ColourObjectId,
        pub pair: [f32; 2],
    }

    #[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
    pub struct EyeControl {
        /// `+0x00`/`+0x04`: where the pupil is travelling to, in texels.
        pub goal: [f32; 2],
        /// `+0x08`/`+0x0C`: where it is now, in texels.
        pub current: [f32; 2],

        pub step: [f32; 2],

        pub shift: [f32; 2],

        pub halt: u8,

        pub move_byte: u8,
        /// `+0x22`: bits 0..1 the eyeball number, bit 2 "recompute the shift".
        pub ball_byte: u8,
        /// `+0x28`/`+0x2C` — the very words `[option+0x320]`/`[option+0x324]`
        /// are: the head-look's `raw - target` residual, pitch then yaw.
        pub gaze: [f32; 2],

        pub binding_initialized: bool,
        /// `[option+0x331] == 1`, set when `RCAD+0x0A` bit 0 enables eyes.
        pub enabled: bool,
        /// The searched `MorphObject` resolved to `[eye+0x24]`.
        pub bound: bool,

        pub bound_node: Option<usize>,
        /// The model's first MorphObject, also searched for clone UV copying
        /// even when this option's own RCAD eye bit is clear.
        pub model_morph_node: Option<usize>,
        /// Exact segment and local node of the same model search result.
        pub model_morph_object: Option<crate::animation_colour::ColourObjectId>,
    }

    impl Default for EyeControl {
        fn default() -> Self {
            Self::new()
        }
    }

    const RECOMPUTE: u8 = 0x04;

    impl EyeControl {
        pub const fn new() -> Self {
            Self {
                goal: [0., 0.],
                current: [0., 0.],
                step: [0., 0.],
                shift: [0., 0.],
                halt: 0,
                move_byte: 0,
                ball_byte: 0,
                gaze: [0., 0.],
                binding_initialized: false,
                enabled: false,
                bound: false,
                bound_node: None,
                model_morph_node: None,
                model_morph_object: None,
            }
        }

        pub fn clear(&mut self) {
            self.goal = [0., 0.];
            self.current = [0., 0.];
            self.shift = [0., 0.];
            self.halt = 0;
            self.move_byte = 0;
            self.ball_byte = 0;
            self.gaze = [0., 0.];
            self.binding_initialized = false;
            self.enabled = false;
            self.bound = false;
            self.bound_node = None;
            self.model_morph_node = None;
            self.model_morph_object = None;
        }

        /// Every live word that distinguishes eye transitions after a seek.
        pub fn fold_digest(&self, mut emit: impl FnMut(u32)) {
            for lane in self
                .goal
                .into_iter()
                .chain(self.current)
                .chain(self.step)
                .chain(self.shift)
                .chain(self.gaze)
            {
                emit(lane.to_bits());
            }
            emit(
                u32::from(self.halt)
                    | (u32::from(self.move_byte) << 8)
                    | (u32::from(self.ball_byte) << 16),
            );
            emit(
                u32::from(self.enabled)
                    | (u32::from(self.bound) << 1)
                    | (u32::from(self.binding_initialized) << 2),
            );
            emit(
                self.bound_node
                    .and_then(|node| u32::try_from(node).ok())
                    .unwrap_or(u32::MAX),
            );
            emit(
                self.model_morph_node
                    .and_then(|node| u32::try_from(node).ok())
                    .unwrap_or(u32::MAX),
            );
            match self.model_morph_object {
                Some(object) => {
                    emit(1);
                    for value in [object.tree_offset as u64, object.node as u64] {
                        emit(value as u32);
                        emit((value >> 32) as u32);
                    }
                }
                None => emit(0),
            }
        }

        /// The active move type, `[+0x21] & 0xF`.
        pub fn move_type(&self) -> u8 {
            self.move_byte & 0x0f
        }

        pub fn saved_move_type(&self) -> u8 {
            (self.move_byte >> 4) & 0x0f
        }

        /// The eyeball number, `[+0x22] & 3`.
        pub fn eyeball_number(&self) -> u8 {
            self.ball_byte & 0x03
        }

        pub fn uv_shift(&self) -> [f32; 2] {
            self.shift
        }

        pub fn set_eye_ball_no(&mut self, number: u8) -> Result<(), EyeDiagnostic> {
            if number >= 4 {
                return Err(EyeDiagnostic::EyeBallNumberOutOfRange { number });
            }
            self.ball_byte = (self.ball_byte & !0x03) | (number & 0x03);
            self.ball_byte = (self.ball_byte & !RECOMPUTE) | RECOMPUTE;
            Ok(())
        }

        pub fn set_eye_move_type(&mut self, kind: u8) {
            if kind == 4 {
                if self.move_byte & 0x0f != 3 {
                    return;
                }
                let saved = (self.move_byte >> 4) & 0x0f;
                self.move_byte = (self.move_byte & !0x0f) | saved;
                return;
            }
            if self.move_byte & 0x0f == 3 {
                self.move_byte = (self.move_byte & !0xf0) | ((kind & 0x0f) << 4);
                return;
            }
            self.move_byte = (self.move_byte & !0x0f) | (kind & 0x0f);
            if kind == 3 {
                return;
            }
            self.move_byte = (self.move_byte & !0xf0) | ((kind & 0x0f) << 4);
        }

        pub fn set_eye_move_manual(&mut self, direction: [f32; 2], rate: f32) {
            self.start(direction, rate);
            self.set_eye_move_type(0);
        }

        #[allow(clippy::manual_clamp)]
        pub fn start(&mut self, direction: [f32; 2], rate: f32) {
            if rate < 0. {
                return;
            }

            self.goal = direction;
            for lane in 0..2 {
                if self.goal[lane] < -INPUT_SCALE {
                    self.goal[lane] = -INPUT_SCALE;
                } else if INPUT_SCALE < self.goal[lane] {
                    self.goal[lane] = INPUT_SCALE;
                }
            }

            self.goal[0] = FULL_U * direction[0] / INPUT_SCALE;
            self.goal[1] = FULL_V * direction[1] / INPUT_SCALE;

            let delta = [
                self.goal[0] - self.current[0],
                self.goal[1] - self.current[1],
            ];

            if delta[0] == 0. && delta[1] == 0. {
                return;
            }

            if rate == 0. {
                self.current = self.goal;
                self.ball_byte = (self.ball_byte & !RECOMPUTE) | RECOMPUTE;
                return;
            }

            self.step = delta;
            let magnitude = [delta[0].abs(), delta[1].abs()];

            if magnitude[1] < magnitude[0] {
                self.step[1] *= magnitude[1] / magnitude[0];
            } else if magnitude[0] < magnitude[1] {
                self.step[0] *= magnitude[0] / magnitude[1];
            }

            for (lane, full) in [FULL_U, FULL_V].into_iter().enumerate() {
                if self.step[lane] == 0. {
                    continue;
                }
                let per_frame = full * rate / INPUT_SCALE;
                self.step[lane] /= magnitude[lane] / per_frame;
            }
        }

        #[allow(clippy::manual_clamp)]
        pub fn eye_move_type_gaze(&mut self) {
            let mut pitch = self.gaze[0];
            if pitch < -GAZE_PITCH_LIMIT {
                pitch = -GAZE_PITCH_LIMIT;
            } else if GAZE_PITCH_LIMIT < pitch {
                pitch = GAZE_PITCH_LIMIT;
            }
            let vertical = INPUT_SCALE * (-pitch / GAZE_PITCH_LIMIT);
            let mut yaw = self.gaze[1];
            if yaw < -GAZE_YAW_LIMIT {
                yaw = -GAZE_YAW_LIMIT;
            } else if GAZE_YAW_LIMIT < yaw {
                yaw = GAZE_YAW_LIMIT;
            }
            let horizontal = INPUT_SCALE * (yaw / GAZE_YAW_LIMIT);
            self.start([horizontal, vertical], GAZE_RATE);
        }

        pub fn travelling(&self) -> bool {
            self.goal[0] != self.current[0] || self.goal[1] != self.current[1]
        }

        pub fn eye_move_type_normal(&mut self, random: &mut dyn EyeRandom) {
            if self.travelling() {
                return;
            }
            if random.range(0, 50) != 0 {
                return;
            }
            let target = if self.current[0] == 0. && self.current[1] == 0. {
                let vertical = random.range(-30, 30) as f32;
                let horizontal = random.range(-30, 30) as f32;
                [horizontal, vertical]
            } else {
                [0., 0.]
            };
            self.start(target, IDLE_RATE);
        }

        pub fn eye_move_type_around(&mut self, random: &mut dyn EyeRandom) {
            if self.travelling() {
                return;
            }
            let vertical = random.range(50, 100) as f32;
            let horizontal = random.range(50, 100) as f32;
            let mut target = [horizontal, vertical];
            if random.range(0, 2) != 0 {
                target[0] *= -1.0f32;
            }
            if random.range(0, 2) != 0 {
                target[1] *= -1.0f32;
            }
            self.start(target, IDLE_RATE);
        }

        pub fn process_move(
            &mut self,
            random: Option<&mut dyn EyeRandom>,
        ) -> Option<EyeDiagnostic> {
            let mut diagnostic = None;
            match (self.move_byte & 0x0f, random) {
                (1, Some(random)) => self.eye_move_type_normal(random),
                (2, Some(random)) => self.eye_move_type_around(random),
                (kind @ (1 | 2), None) if !self.travelling() => {
                    diagnostic = Some(EyeDiagnostic::AutomaticTypeNeedsRandom { kind });
                }
                (3, _) => self.eye_move_type_gaze(),

                _ => {}
            }
            if !self.travelling() {
                return diagnostic;
            }

            self.current[0] += self.step[0];
            self.current[1] += self.step[1];

            for lane in 0..2 {
                let arrived = if self.step[lane] < 0. {
                    self.current[lane] <= self.goal[lane]
                } else {
                    self.goal[lane] <= self.current[lane]
                };
                if arrived {
                    self.current[lane] = self.goal[lane];
                    self.step[lane] = 0.;
                }
            }

            self.ball_byte = (self.ball_byte & !RECOMPUTE) | RECOMPUTE;
            diagnostic
        }

        pub fn process(
            &mut self,
            random: Option<&mut dyn EyeRandom>,
        ) -> (bool, Option<EyeDiagnostic>) {
            if !self.bound {
                return (false, Some(EyeDiagnostic::NotBoundToPolygonObject));
            }
            if self.halt != 0 {
                return (false, None);
            }
            let diagnostic = self.process_move(random);

            if (self.ball_byte >> 2) & 1 == 1 {
                let bits = self.ball_byte & 0x03;
                let mut horizontal = self.current[0];
                let mut vertical = self.current[1];
                if bits & 1 != 0 {
                    horizontal += QUADRANT;
                }
                if bits & 2 != 0 {
                    vertical += QUADRANT;
                }
                self.shift = [horizontal * TEXEL_RECIPROCAL, vertical * TEXEL_RECIPROCAL];
                self.ball_byte &= !RECOMPUTE;
            }
            (true, diagnostic)
        }
    }
}

fn normalize3(v: [f32; 3]) -> io::Result<[f32; 3]> {
    let square = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !(square > 0.) || !square.is_finite() {
        return Err(unsupported("head-look pitch axis has no length"));
    }
    let scale = 1.0 / square.sqrt();
    Ok([v[0] * scale, v[1] * scale, v[2] * scale])
}

fn ang_axis_to_matrix(axis: [f32; 3], angle: f32) -> io::Result<[[f32; 3]; 3]> {
    let cosine = fast_cos(angle)?;
    let sine = fast_sin(angle)?;
    let one_minus = 1.0f32 - cosine;
    let (x, y, z) = (axis[0], axis[1], axis[2]);
    Ok([
        [
            cosine + one_minus * (x * x),
            one_minus * (y * x) - sine * z,
            one_minus * (z * x) + sine * y,
        ],
        [
            one_minus * (x * y) + sine * z,
            cosine + one_minus * (y * y),
            one_minus * (z * y) - sine * x,
        ],
        [
            one_minus * (x * z) - sine * y,
            sine * x + one_minus * (y * z),
            cosine + one_minus * (z * z),
        ],
    ])
}

/// CQuaternion::FromMatrix 1E8720. `m[row][lane]` is the CMatrix word at
/// `row * 0x10 + lane * 4`; `[+0x3C]` is the 1.0 angAxisToMatrix 29C6BC stores.
fn quaternion_from_matrix(m: [[f32; 3]; 3]) -> io::Result<[f32; 4]> {
    let trace = ((m[0][0] + m[1][1]) + m[2][2]) + 1.0f32;
    if trace < 1.0 {
        // 1E87D0..1E8974, the largest-diagonal branch: a turn past 120
        // degrees. `c.le.s m00, m11` (1E87D0) picks lane 1 on a tie, and lane
        // 2 wins only when `c.le.s m22, m[i][i]` (1E8808) is false.
        let mut i = if m[0][0] <= m[1][1] { 1 } else { 0 };
        if !(m[2][2] <= m[i][i]) {
            i = 2;
        }
        // 1E8818..1E883C: the two lanes after `i`, each wrapped past 2.
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        // 1E8880..1E88B0: 2.0 * sqrt(1.0 + ((m[i][i] - m[j][j]) - m[k][k])).
        let factor = 2.0f32 * (1.0f32 + ((m[i][i] - m[j][j]) - m[k][k])).sqrt();
        // With `i` the largest diagonal and the trace below one the root's
        // operand is above one: only a non-finite matrix lands here.
        if !(factor > 0.) || !factor.is_finite() {
            return Err(unsupported("head-look FromMatrix factor is degenerate"));
        }
        // 1E88D8/1E88F4 stores 0.25 * factor in lane `i`; 1E890C is the
        // 1.0 / factor the other three lanes share (1E893C..1E8974).
        let reciprocal = 1.0f32 / factor;
        let mut q = [0.0f32; 4];
        q[i] = 0.25f32 * factor;
        q[j] = reciprocal * (m[i][j] + m[j][i]);
        q[k] = reciprocal * (m[i][k] + m[k][i]);
        q[3] = reciprocal * (m[j][k] - m[k][j]);
        return Ok(q);
    }
    let factor = 2.0f32 * trace.sqrt();
    if !(factor > 0.) || !factor.is_finite() {
        return Err(unsupported("head-look FromMatrix factor is degenerate"));
    }
    let reciprocal = 1.0f32 / factor;
    Ok([
        reciprocal * (m[1][2] - m[2][1]),
        reciprocal * (m[2][0] - m[0][2]),
        reciprocal * (m[0][1] - m[1][0]),
        0.25f32 * factor,
    ])
}

fn rotate_unit(axis: [f32; 3], angle: f32) -> io::Result<[f32; 4]> {
    let [cosine, sine] = precious_sincos(0.5f32 * angle)?;
    quaternion_normalize([axis[0] * sine, axis[1] * sine, axis[2] * sine, cosine])
}

fn euler_quaternion(euler: [f32; 3]) -> io::Result<[f32; 4]> {
    let x = rotate_unit([-1., 0., 0.], euler[0])?;
    let y = rotate_unit([0., -1., 0.], euler[1])?;
    let z = rotate_unit([0., 0., 1.], euler[2])?;
    quaternion_normalize(quaternion_multiply(quaternion_multiply(x, y), z))
}

pub fn look_at(target: [f32; 3], look_origin: [f32; 3]) -> (f32, f32) {
    let dx = look_origin[0] - target[0];
    let dy = look_origin[1] - target[1];
    let dz = look_origin[2] - target[2];
    if dx * dx == 0. && dz * dz == 0. {
        return (if dy < 0. { HALF_PI } else { -HALF_PI }, 0.);
    }
    let horizontal = (dx * dx + dz * dz).sqrt();
    ((-dy).atan2(horizontal), dx.atan2(dz))
}

// ---------------------------------------------------------------------------
// RCAD option data
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LookLimits {
    /// `+0x80`, the pitch lower bound.
    pub pitch_min: f32,
    /// `+0x84`, the pitch upper bound — clamped **first**.
    pub pitch_max: f32,
    /// `+0x88`, the symmetric yaw bound.
    pub yaw: f32,
}

/// The rest of the `RCAD` head-look record.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LookAttributes {
    pub joints: u8,

    pub weights: [f32; MAX_JOINTS],

    pub axis_z: bool,
    pub limits: LookLimits,
}

impl LookAttributes {
    /// Decode a `CharaAttrData` (`RCAD`) buffer. The engine reads the same
    /// four fields and nothing else for the head-look.
    pub fn from_chara_attr(buffer: &[u8]) -> io::Result<Self> {
        if buffer.len() < 0x8c || buffer.get(..4) != Some(b"RCAD") {
            return Err(unsupported("not an RCAD CharaAttrData buffer"));
        }
        let float_at = |offset: usize| -> io::Result<f32> {
            let bytes = buffer
                .get(offset..offset + 4)
                .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
                .ok_or_else(|| unsupported("RCAD buffer is short"))?;
            Ok(f32::from_le_bytes(bytes))
        };
        let byte = buffer.get(0x0a).copied().unwrap_or_default();
        let joints = (byte >> 1) & 7;
        let mut weights = [0.; MAX_JOINTS];
        for (index, weight) in weights.iter_mut().enumerate().take(joints as usize) {
            *weight = float_at(0x64 + 4 * index)?;
        }
        Ok(Self {
            joints,
            weights,
            axis_z: byte & 0x10 != 0,
            limits: LookLimits {
                pitch_min: float_at(0x80)?,
                pitch_max: float_at(0x84)?,
                yaw: float_at(0x88)?,
            },
        })
    }
}

// ---------------------------------------------------------------------------
// r_chrcapture.cpp — resolving the capture
// ---------------------------------------------------------------------------

pub mod capture {

    pub const LOOK_BONE_NAME: &[u8] = b"LOOK";

    pub const ROOT_FALLBACK: u8 = 0x20;

    pub const STORED_MATRIX: u8 = 0x40;

    pub const POSITION: u8 = 0x04;

    pub const OFFSET_IN_TARGET_FRAME: u8 = 0x40;

    fn transform_row(row: [f32; 4], offset: [f32; 4], lane: usize) -> f32 {
        let p = [
            row[0] * offset[0],
            row[1] * offset[1],
            row[2] * offset[2],
            row[3] * offset[3],
        ];
        match lane {
            0 => ((p[0] + p[1]) + p[2]) + p[3],
            1 => ((p[1] + p[0]) + p[2]) + p[3],
            2 => ((p[2] + p[1]) + p[0]) + p[3],
            _ => ((p[3] + p[1]) + p[2]) + p[0],
        }
    }

    pub fn calculate_position(
        matrix: &[[f32; 4]; 4],
        offset: [f32; 4],
        offset_in_target_frame: bool,
        enabled: [bool; 3],
    ) -> [f32; 3] {
        let local = if offset_in_target_frame {
            [
                transform_row(matrix[0], offset, 0),
                transform_row(matrix[1], offset, 1),
                transform_row(matrix[2], offset, 2),
                transform_row(matrix[3], offset, 3),
            ]
        } else {
            offset
        };
        let mut point = [0.; 3];

        if enabled[0] {
            point[0] = local[0] + matrix[0][3];
        }

        if enabled[2] {
            point[2] = local[2] + matrix[2][3];
        }

        if enabled[1] {
            point[1] = matrix[1][3] + local[1];
        }
        point
    }
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CaptureOffset {
    pub vector: [f32; 3],

    pub local: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LookTarget {
    Vector([f32; 3]),

    Character {
        character: u16,
        variant: u16,
        /// CCharacterCapture+0x90, the target node. `None` is the null
        /// pointer CCharacterOption::SetTargetCharacter replaces with "LOOK"
        /// (29D2E0..29D300).
        name: Option<[u8; 16]>,

        offset: CaptureOffset,
    },

    MapObject {
        /// CCharacterCapture+0x90, the background node. `None` is the null
        /// pointer CCharacterOption::SetTargetMapObject degrades to
        /// SetHeadAngle(0, 0, 1) (29D190, 29D248..29D254).
        name: Option<[u8; 16]>,
        offset: CaptureOffset,
    },

    Camera,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadLookCommand {
    pub pitch_offset: Option<f32>,

    pub yaw_offset: Option<f32>,
    pub request: HeadLookRequest,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum HeadLookRequest {
    Capture {
        target: LookTarget,
        postprocess: u32,
        duration: f32,
    },

    HeadAngle {
        pitch: f32,
        yaw: f32,
        flags: u32,
    },

    ClearCapture,
}

// ---------------------------------------------------------------------------
// Per-tick input and output
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CaptureResolution {
    Resolved {
        look_origin: [f32; 3],
        target: [f32; 3],
        root_yaw: f32,
    },

    ResolvedWithoutLookNode,

    Failed,
    /// The session could not supply LOOK matrices this tick. This is the case
    /// `event-playback-audit.md` finding 3 records as "head capture awaiting
    /// full-tick LOOK matrices"; it is a **port** state with no engine
    /// counterpart, reported once and held.
    MatricesUnavailable,
    /// The option has no armed capture (flag bit 2 clear).
    NoCapture,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChainJoint {
    /// Whatever the session uses to name a node; carried through verbatim.
    pub node: u32,
    /// The node's live local quaternion `[node+0x30]` **after** the animation
    /// pose has been applied.
    pub rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct StepInput<'a> {
    pub sync: f32,

    pub attached_clone: bool,
    pub attributes: &'a LookAttributes,
    pub capture: CaptureResolution,

    pub chain: &'a [ChainJoint],
}

/// Port states with no engine counterpart, or engine paths this port refuses
/// to guess. Never a substitute for a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HeadLookDiagnostic {
    /// Finding 3: the full simulation must supply LOOK matrices.
    AwaitingLookMatrices,

    TargetRejectedBeyondYawLimit,
    /// The chain ran out before `joints` nodes. The session must write
    /// `available` back into `CharaAttrData+0x0A` bits 1..3.
    ChainShorterThanJointCount {
        available: u8,
        requested: u8,
    },
}

const MAX_DIAGNOSTICS: usize = 3;

/// One solved joint override. Rotations only — see the D007 note above.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JointRotation {
    pub node: u32,
    pub rotation: [f32; 4],
}

/// Reusable per-tick output. Fixed capacity: a tick allocates nothing.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HeadLookOutput {
    joints: [JointRotation; MAX_JOINTS],
    joint_count: usize,

    pub gaze: [f32; 2],
    diagnostics: [Option<HeadLookDiagnostic>; MAX_DIAGNOSTICS],
    diagnostic_count: usize,
}

impl Default for HeadLookOutput {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadLookOutput {
    pub fn new() -> Self {
        Self {
            joints: [JointRotation {
                node: 0,
                rotation: [0., 0., 0., 1.],
            }; MAX_JOINTS],
            joint_count: 0,
            gaze: [0., 0.],
            diagnostics: [None; MAX_DIAGNOSTICS],
            diagnostic_count: 0,
        }
    }
    fn reset(&mut self) {
        self.joint_count = 0;
        self.diagnostic_count = 0;
        self.diagnostics = [None; MAX_DIAGNOSTICS];
    }
    fn push_joint(&mut self, joint: JointRotation) {
        if let Some(slot) = self.joints.get_mut(self.joint_count) {
            *slot = joint;
            self.joint_count += 1;
        }
    }
    fn note(&mut self, diagnostic: HeadLookDiagnostic) {
        if let Some(slot) = self.diagnostics.get_mut(self.diagnostic_count) {
            *slot = Some(diagnostic);
            self.diagnostic_count += 1;
        }
    }
    pub fn joints(&self) -> &[JointRotation] {
        self.joints.get(..self.joint_count).unwrap_or(&[])
    }

    pub fn copy_master_chain(
        &mut self,
        master_chain: &[ChainJoint],
        master_solved: &HeadLookOutput,
        clone_chain: &[ChainJoint],
    ) -> io::Result<()> {
        self.reset();
        if clone_chain.len() < master_chain.len() {
            return Err(io::Error::other("clone LOOK chain shorter than master"));
        }
        for (source, destination) in master_chain.iter().zip(clone_chain) {
            let rotation = master_solved
                .joints()
                .iter()
                .find(|joint| joint.node == source.node)
                .map_or(source.rotation, |joint| joint.rotation);
            self.push_joint(JointRotation {
                node: destination.node,
                rotation,
            });
        }
        Ok(())
    }
    pub fn diagnostics(&self) -> impl Iterator<Item = HeadLookDiagnostic> + '_ {
        self.diagnostics
            .iter()
            .take(self.diagnostic_count)
            .filter_map(|entry| *entry)
    }
}

// ---------------------------------------------------------------------------
// The per-axis position lanes D007 is about
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PositionAxis {
    pub node: u32,
    pub axis: u8,
    pub value: f32,
}

/// The override set the session hands to hierarchy evaluation.
///
/// **D007**: [`Self::apply_head_look`] writes [`Self::rotation`] and cannot
/// reach [`Self::position_axis`]. Reuse one of these per character and call
/// [`Self::reset`] each tick — capacity is kept, so no tick allocates.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NodeOverrides {
    pub rotation: Vec<(u32, [f32; 4])>,
    pub position_axis: Vec<PositionAxis>,
}

impl NodeOverrides {
    pub fn with_capacity(nodes: usize, lanes: usize) -> Self {
        Self {
            rotation: Vec::with_capacity(nodes),
            position_axis: Vec::with_capacity(lanes),
        }
    }
    /// Clear both lists, keeping their buffers.
    pub fn reset(&mut self) {
        self.rotation.clear();
        self.position_axis.clear();
    }

    pub fn set_rotation(&mut self, node: u32, rotation: [f32; 4]) {
        match self.rotation.iter_mut().find(|entry| entry.0 == node) {
            Some(entry) => entry.1 = rotation,
            None => self.rotation.push((node, rotation)),
        }
    }
    pub fn set_position_axis(&mut self, lane: PositionAxis) {
        match self
            .position_axis
            .iter_mut()
            .find(|entry| entry.node == lane.node && entry.axis == lane.axis)
        {
            Some(entry) => entry.value = lane.value,
            None => self.position_axis.push(lane),
        }
    }
    /// Apply a solved head-look. Rotations only.
    pub fn apply_head_look(&mut self, output: &HeadLookOutput) {
        for joint in output.joints() {
            self.set_rotation(joint.node, joint.rotation);
        }
    }
}

// ---------------------------------------------------------------------------
// The option object
// ---------------------------------------------------------------------------

/// Flag byte `[option+0x04]`.
pub mod flags {

    pub const IK_ENABLED: u8 = 0x01;

    pub const EASE: u8 = 0x02;

    pub const CAPTURE: u8 = 0x04;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadLook {
    /// `+0x04`.
    pub flags: u8,
    /// `+0x10`, `+0x14`: the offset-applied, **unclamped** pair.
    pub raw: [f32; 2],
    /// `+0x18`, `+0x1C`: the clamped pair the ease aims at.
    pub target: [f32; 2],
    /// `+0x20`, `+0x24`: what the IK turns the chain by.
    pub current: [f32; 2],
    /// `+0x28`, `+0x2C`: the capture-angle offsets, added before the clamps.
    pub offsets: [f32; 2],
    /// `+0x30` / `+0x3C`: where the running ease started.
    pub origin: [f32; 2],
    /// `+0x34` / `+0x40`: the target the running ease was armed with.
    pub previous: [f32; 2],
    /// `+0x38` / `+0x44`: independent per-axis frame counters, 15.0 when idle.
    pub counters: [f32; 2],
    /// `+0x5C`: `duration` as the engine stores it — 1.0 for a continuous
    /// (negative) request, the requested frames otherwise, 0.0 when no capture
    /// is armed.
    pub duration: f32,

    pub continuous: bool,
    /// The armed selection, for the session's capture resolver.
    pub target_selection: Option<LookTarget>,

    pub eye: eye::EyeControl,
    /// The session's record of what it has already applied to [`Self::eye`].
    reported_missing_matrices: bool,
}

impl Default for HeadLook {
    fn default() -> Self {
        Self::init_param()
    }
}

impl HeadLook {
    pub fn init_param() -> Self {
        Self {
            flags: 0,
            raw: [0., 0.],
            target: [0., 0.],
            current: [0., 0.],
            offsets: [0., 0.],
            origin: [0., 0.],
            previous: [0., 0.],
            counters: [EASE_FRAMES, EASE_FRAMES],
            duration: 0.,
            continuous: false,
            target_selection: None,
            eye: eye::EyeControl::new(),
            reported_missing_matrices: false,
        }
    }

    pub fn set_head_angle(&mut self, pitch: f32, yaw: f32, request_flags: u32) {
        self.target_selection = None;
        self.duration = 0.;
        self.continuous = false;
        self.raw = [pitch, yaw];
        self.target = [pitch, yaw];
        self.flags &= !(flags::EASE | flags::CAPTURE);
        if request_flags & 1 != 0 {
            self.flags |= flags::EASE;
        }
        self.reported_missing_matrices = false;
    }

    pub fn apply(&mut self, command: &HeadLookCommand) {
        self.flags |= flags::IK_ENABLED;
        if let Some(pitch) = command.pitch_offset {
            self.offsets[0] = pitch;
        }
        if let Some(yaw) = command.yaw_offset {
            self.offsets[1] = yaw;
        }
        match &command.request {
            HeadLookRequest::Capture {
                target,
                postprocess,
                duration,
            } => {
                self.target_selection = Some(target.clone());

                self.continuous = *duration < 0.;
                self.duration = if *duration < 0. { 1.0 } else { *duration };
                self.flags &= !flags::EASE;
                if postprocess & 1 != 0 {
                    self.flags |= flags::EASE;
                }
                self.flags |= flags::CAPTURE;
                self.reported_missing_matrices = false;
            }
            HeadLookRequest::HeadAngle { pitch, yaw, flags } => {
                self.set_head_angle(*pitch, *yaw, *flags);
            }
            HeadLookRequest::ClearCapture => {
                self.target_selection = None;
                self.duration = 0.;
                self.continuous = false;
                self.raw = [0., 0.];
                self.target = [0., 0.];
                self.reported_missing_matrices = false;
            }
        }
    }

    pub fn calc_look_direction(
        &mut self,
        look_origin: [f32; 3],
        target: [f32; 3],
        root_yaw: f32,
        limits: &LookLimits,
    ) -> bool {
        let (pitch, yaw) = look_at(target, look_origin);

        let mut yaw = (PI + yaw) - root_yaw;
        if yaw < -PI {
            yaw += TWO_PI;
        } else if !(yaw <= PI) {
            yaw -= TWO_PI;
        }
        self.apply_look_angles(pitch, yaw, limits)
    }

    pub fn apply_look_angles(&mut self, pitch: f32, yaw: f32, limits: &LookLimits) -> bool {
        if yaw < -YAW_ACCEPT || !(yaw <= YAW_ACCEPT) {
            return false;
        }

        let pitch = pitch + self.offsets[0];
        let yaw = yaw + self.offsets[1];
        self.raw = [pitch, yaw];

        let mut clamped_pitch = pitch;
        if !(clamped_pitch <= limits.pitch_max) {
            clamped_pitch = limits.pitch_max;
        }
        if clamped_pitch < limits.pitch_min {
            clamped_pitch = limits.pitch_min;
        }

        let magnitude = if yaw < 0. { -yaw } else { yaw };
        let clamped_yaw = if magnitude <= limits.yaw {
            yaw
        } else if yaw < 0. {
            -limits.yaw
        } else {
            limits.yaw
        };
        self.target = [clamped_pitch, clamped_yaw];
        true
    }

    fn ease_axis(&mut self, axis: usize, sync: f32) {
        let Some(&target) = self.target.get(axis) else {
            return;
        };
        let previous = self.previous[axis];
        if target != previous {
            let mut difference = previous - target;
            if difference < 0. {
                difference *= -1.0f32;
            }
            if !(difference <= RETARGET_EPSILON) {
                self.origin[axis] = self.current[axis];
                self.previous[axis] = target;
                self.counters[axis] = 0.;
            }
        }
        let count = self.counters[axis];
        if count < EASE_FRAMES {
            let origin = self.origin[axis];
            self.current[axis] = origin + count * (self.previous[axis] - origin) / EASE_FRAMES;
            self.counters[axis] = count + sync;
        }
    }

    pub fn step(&mut self, input: &StepInput<'_>, output: &mut HeadLookOutput) -> io::Result<()> {
        output.reset();
        if input.attached_clone {
            return Ok(());
        }
        if self.flags & flags::CAPTURE != 0 {
            let armed = self.duration > 0.;
            if armed {
                match input.capture {
                    CaptureResolution::Resolved {
                        look_origin,
                        target,
                        root_yaw,
                    } => {
                        if !self.calc_look_direction(
                            look_origin,
                            target,
                            root_yaw,
                            &input.attributes.limits,
                        ) {
                            output.note(HeadLookDiagnostic::TargetRejectedBeyondYawLimit);
                        }
                    }
                    CaptureResolution::ResolvedWithoutLookNode => {
                        if !self.apply_look_angles(0., 0., &input.attributes.limits) {
                            output.note(HeadLookDiagnostic::TargetRejectedBeyondYawLimit);
                        }
                    }
                    CaptureResolution::Failed => {
                        self.raw = [0., 0.];
                        self.target = [0., 0.];
                    }
                    CaptureResolution::MatricesUnavailable => {
                        if !self.reported_missing_matrices {
                            self.reported_missing_matrices = true;
                            output.note(HeadLookDiagnostic::AwaitingLookMatrices);
                        }
                    }
                    CaptureResolution::NoCapture => {}
                }

                if !self.continuous {
                    self.duration -= input.sync;
                }
            }
        }
        if self.flags & flags::EASE == 0 {
            self.current = self.target;
            self.flags |= flags::EASE;
        } else {
            self.ease_axis(1, input.sync);
            self.ease_axis(0, input.sync);
        }
        if self.flags & flags::IK_ENABLED != 0 {
            self.inverse_kinematics(input, output)?;
        } else {
            self.current = [0., 0.];
            self.previous = [0., 0.];
        }

        output.gaze = [self.raw[0] - self.target[0], self.raw[1] - self.target[1]];
        self.eye.gaze = output.gaze;
        Ok(())
    }

    fn inverse_kinematics(
        &self,
        input: &StepInput<'_>,
        output: &mut HeadLookOutput,
    ) -> io::Result<()> {
        solve_chain(self.current, input.attributes, input.chain, output)
    }
}

pub fn solve_chain(
    current: [f32; 2],
    attributes: &LookAttributes,
    chain: &[ChainJoint],
    output: &mut HeadLookOutput,
) -> io::Result<()> {
    let requested = attributes.joints as usize;
    if requested == 0 {
        return Ok(());
    }

    if current == [0., 0.] {
        return Ok(());
    }
    if chain.len() < requested {
        output.note(HeadLookDiagnostic::ChainShorterThanJointCount {
            available: chain.len().min(MAX_JOINTS) as u8,
            requested: attributes.joints,
        });
    }
    for (index, joint) in chain.iter().enumerate().take(requested) {
        let Some(&weight) = attributes.weights.get(index) else {
            break;
        };

        if weight == 0. {
            continue;
        }
        let mut quaternion = joint.rotation;
        if index == 0 {
            let axis = normalize3(make_matrix_column1(quaternion))?;
            let matrix = ang_axis_to_matrix(axis, -current[0])?;
            let pitch = quaternion_from_matrix(matrix)?;
            quaternion = quaternion_multiply(quaternion, pitch);
        }

        let turn = weight * -current[1];
        let euler = if attributes.axis_z {
            [0., 0., turn]
        } else {
            [turn, 0., 0.]
        };
        let solved =
            quaternion_normalize(quaternion_multiply(quaternion, euler_quaternion(euler)?))?;
        output.push_joint(JointRotation {
            node: joint.node,
            rotation: solved,
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/head_look/tests.rs"]
mod tests;
