use super::r5900::{add, add_register, cvt_s_w, div, div_register, mul, mul_register, sub};
use crate::movement::AutoRate;
use std::io;
const TAU: f32 = f32::from_bits(0x40c90fdb);
const PI: f32 = f32::from_bits(0x40490fdb);
const NO_TARGET: f32 = -100.0;
/// The turn one right-stick unit adds.
const STICK_TURN: f32 = f32::from_bits(0x3b8efa35);
/// The radius or height one full 128 of stick adds.
const STICK_DOLLY: f32 = 20.0;
/// The stick word's divisor.
const STICK_RANGE: f32 = 128.0;
/// `fmodf` by 2pi, then `c.lt.s 0` and add.s 2pi, as the orbit camera's
/// angle wraps do.
pub fn wrap(value: f32) -> f32 {
    let value = crate::world::fall_ground::fmodf(value, TAU);
    if crate::fall_control::ee::lt(value, 0.0) {
        add(value, TAU)
    } else {
        value
    }
}
fn arc(from: f32, to: f32) -> f32 {
    let delta = sub(wrap(to), wrap(from));
    if delta.abs() > PI {
        if delta < 0.0 {
            add(delta, TAU)
        } else {
            sub(delta, TAU)
        }
    } else {
        delta
    }
}

/// `sqrt.s`: the root of |x| rounded to nearest.
fn sqrt(value: f32) -> f32 {
    crate::fall_control::ee::sqrt(value)
}

/// VU0 VSQRT: the root of |x| truncated.
fn vsqrt(value: f32) -> f32 {
    crate::fall_control::ee::vsqrt(value)
}

/// `sub.s` on COP1 words: `add.s` with the second operand's sign bit flipped.
fn sub_register(a: f32, b: f32) -> f32 {
    add_register(a, f32::from_bits(b.to_bits() ^ 0x8000_0000))
}

/// A COP1 word as a host float. The FPU has no Inf or NaN: an exponent-255
/// word (a zero divisor's +/-Fmax, or an overflow) is an ordinary number past
/// every host finite one, so it is held as +/-`f32::MAX`.
fn finite(value: f32) -> f32 {
    if value.to_bits() & 0x7f80_0000 == 0x7f80_0000 {
        f32::from_bits((value.to_bits() & 0x8000_0000) | f32::MAX.to_bits())
    } else {
        value
    }
}
/// The pad words the orbit camera reads under flags bit 31, as the frame's
/// pad read left them. The default is a pad at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct OrbitPad {
    /// The right stick X/Y words (+/-90, up negative). The camera zeroes its
    /// copies when the analog read failed, which only happens when the
    /// words are already zero, so the words carry the test.
    pub right_stick: [i32; 2],
    /// The new-press word; the camera tests mask 4, R3.
    pub pressed: u16,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OrbitCamera {
    pub flags: u32,
    pub yaw: f32,
    target: f32,
    acceleration: f32,
    pub velocity: f32,
    pub limits: [f32; 3],
    pub radius: f32,
    radius_rate: Option<AutoRate>,
    pub height: f32,
    height_rate: Option<AutoRate>,
    pub collision_height: f32,
    remainder: f32,
    accelerated: bool,
    approaching: bool,
    /// The pad words the next Run reads; `set_field_pad` latches them and
    /// `advance` takes them, so a Run nothing latched for reads a pad at rest.
    #[serde(default)]
    pad: OrbitPad,
    /// The stick mode, a single global: 0 the right stick turns the orbit, 1
    /// it moves the radius and height. Zero at start; only the R3 toggle
    /// writes it.
    #[serde(default)]
    pub stick_mode: i32,
}
impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            flags: 0,
            yaw: 0.0,
            target: NO_TARGET,
            acceleration: f32::from_bits(0x3c0efa35),
            velocity: 0.0,
            limits: [0.0; 3],
            radius: 1000.0,
            radius_rate: None,
            height: 1000.0,
            height_rate: None,
            collision_height: 1.0,
            remainder: 0.0,
            accelerated: false,
            approaching: false,
            pad: OrbitPad::default(),
            stick_mode: 0,
        }
    }
}
impl OrbitCamera {
    pub fn from_camera(&mut self, eye: [f32; 3], target: [f32; 3]) {
        let dx = sub(eye[0], target[0]);
        let dz = sub(eye[2], target[2]);
        self.radius = sqrt(add(mul(dx, dx), mul(dz, dz)));
        self.height = if self.flags & 1 != 0 {
            eye[1]
        } else {
            sub(eye[1], target[1])
        };
        // The camera matrix's look column (column 2, the normalised
        // eye-to-target direction), atan2f of (look.z, look.x), sub.s from
        // 3pi/2, then the fmodf/add.s wrap twice.
        let [look_x, look_z] = match crate::camera_runtime::look_at_world(eye, target, 0.0) {
            Ok(matrix) => [matrix[0][2], matrix[2][2]],
            Err(_) => [sub(target[0], eye[0]), sub(target[2], eye[2])],
        };
        let heading = crate::world::fall_ground::atan2f(look_z, look_x);
        self.yaw = wrap(wrap(sub(f32::from_bits(0x4096cbe4), heading)));
        self.target = NO_TARGET;
        self.velocity = 0.0;
    }

    pub fn add_acceleration(&mut self, value: f32) {
        self.velocity = add(self.velocity, value)
            .min(self.limits[0])
            .max(self.limits[1]);
        self.accelerated = true;
    }
    /// Reversing orbit direction clears angular velocity before adding the
    /// new acceleration.
    pub fn add_acceleration_reset_direction(&mut self, value: f32) {
        if (self.velocity < 0.0) != (value < 0.0) {
            self.velocity = 0.0;
        }
        self.add_acceleration(value);
    }
    pub fn pending_yaw(&self) -> Option<f32> {
        (self.target != NO_TARGET).then_some(self.target)
    }
    pub fn clear_pending_yaw(&mut self) {
        self.target = NO_TARGET;
        self.approaching = false;
    }
    /// Turns toward `value` with `acceleration`, which is distinct from the
    /// stored friction/limits. A request within its tolerance leaves
    /// the existing target and velocity unchanged.
    pub fn set_rotate(&mut self, value: f32, acceleration: f32) {
        let delta = arc(self.yaw, value);
        if delta.abs() > acceleration.abs() {
            let mut target = wrap(value);
            if delta < 0.0 && self.yaw < target {
                target = sub(target, TAU);
            }
            if delta >= 0.0 && self.yaw > target {
                target = add(target, TAU);
            }
            self.target = target;
            self.acceleration = acceleration;
            self.approaching = true;
        }
    }
    pub fn set_yaw(&mut self, value: f32, frames: u16) {
        match frames {
            0 => {
                self.yaw = wrap(value);
                self.target = NO_TARGET;
                self.velocity = 0.0;
            }
            u16::MAX => self.add_acceleration(value),
            _ => {
                let step = f32::from_bits(0x3c0efa35);
                let delta = arc(self.yaw, value);
                if delta.abs() > step {
                    let mut target = wrap(value);
                    if delta < 0.0 && self.yaw < target {
                        target = sub(target, TAU);
                    }
                    if delta >= 0.0 && self.yaw > target {
                        target = add(target, TAU);
                    }
                    self.target = target;
                    self.acceleration = step;
                    self.approaching = true;
                }
            }
        }
    }
    pub fn set_dimensions(
        &mut self,
        radius: Option<f32>,
        height: Option<f32>,
        distance: Option<f32>,
        frames: u16,
    ) {
        if let Some(value) = radius {
            Self::dimension(&mut self.radius, &mut self.radius_rate, value, frames);
        }
        if let Some(value) = height {
            Self::dimension(&mut self.height, &mut self.height_rate, value, frames);
        }
        if let Some(value) = distance {
            // Command 0x52 is a bare div.s by sqrt(r*r + h*h): with both
            // lanes zero the scale is +/-Fmax, and mul.s leaves each zero lane
            // zero where the host would store NaN.
            let scale = div_register(
                value,
                sqrt(add(
                    mul(self.radius, self.radius),
                    mul(self.height, self.height),
                )),
            );
            let radius = finite(mul_register(self.radius, scale));
            let height = finite(mul_register(self.height, scale));
            Self::dimension(&mut self.radius, &mut self.radius_rate, radius, frames);
            Self::dimension(&mut self.height, &mut self.height_rate, height, frames);
        }
    }
    fn dimension(current: &mut f32, rate: &mut Option<AutoRate>, value: f32, frames: u16) {
        if frames == 0 {
            *current = value;
        } else {
            *rate = Some(AutoRate::set_param(
                0x100,
                f32::from(frames),
                *current,
                value,
            ));
        }
    }
    /// Latch the pad words the next Run reads under flags bit 31: the right
    /// stick words and the new-press word.
    pub fn set_field_pad(&mut self, right_stick: [i32; 2], pressed: u16) {
        self.pad = OrbitPad {
            right_stick,
            pressed,
        };
    }
    /// The stick block flags bit 31 admits (command 0x51 mode 1 with argument
    /// bit 0x40). It runs once a Run, ahead of the radius and height rates.
    fn run_field_pad(&mut self, pad: OrbitPad) {
        // A new R3 press makes the mode 1 - (mode & 1).
        if pad.pressed & crate::pad::R3 != 0 {
            self.stick_mode = 1 - (self.stick_mode & 1);
        }
        let [x, y] = pad.right_stick;
        if self.stick_mode == 0 {
            // Adds acceleration -(turn * x) / 128, clamped to the limits and
            // marking the frame accelerated.
            if x != 0 {
                let turn = mul(STICK_TURN, cvt_s_w(x));
                self.add_acceleration(div(-turn, STICK_RANGE));
            }
        } else {
            // radius += 20 * x / 128, unclamped.
            if x != 0 {
                let step = div(mul(STICK_DOLLY, cvt_s_w(x)), STICK_RANGE);
                self.radius = add(self.radius, step);
            }
            // height += 20 * y / 128, unclamped.
            if y != 0 {
                let step = div(mul(STICK_DOLLY, cvt_s_w(y)), STICK_RANGE);
                self.height = add(self.height, step);
            }
        }
    }
    pub fn advance(&mut self, sync: f32) {
        let pad = std::mem::take(&mut self.pad);
        if self.flags & 0x8000_0000 != 0 {
            self.run_field_pad(pad);
        }
        for (value, rate) in [
            (&mut self.radius, &mut self.radius_rate),
            (&mut self.height, &mut self.height_rate),
        ] {
            if let Some(rate) = rate.as_mut() {
                if rate.run(sync) {
                    *value = rate.value();
                }
            }
        }
        self.remainder = add(self.remainder, sync);
        while self.remainder >= 1.0 {
            let friction = self.limits[2];
            if self.approaching {
                let delta = arc(self.yaw, self.target);
                let distance = delta.abs();
                // A bare div.s velocity/friction: a zero friction gives
                // +/-Fmax steps, and mul.s carries that word, so a resting
                // camera has a zero stopping distance (0 * Fmax) and still
                // accelerates where a host 0/0 NaN would take the braking
                // branch.
                let stopping_steps = div_register(self.velocity, friction).abs();
                let travel = mul_register(self.velocity, stopping_steps);
                let stopping_distance = finite(mul_register(0.5, travel).abs());
                if distance > stopping_distance {
                    if distance < self.acceleration {
                        self.yaw = self.target;
                        self.target = NO_TARGET;
                        self.velocity = 0.0;
                    } else {
                        let acceleration = self.acceleration.min(sub(distance, stopping_distance));
                        self.add_acceleration(if delta < 0.0 {
                            -acceleration
                        } else {
                            acceleration
                        });
                    }
                } else {
                    let velocity = sqrt(mul(mul(2.0, distance), friction));
                    self.velocity = if delta < 0.0 { -velocity } else { velocity };
                    self.approaching = false;
                }
            }
            if self.velocity != 0.0 {
                let previous = self.yaw;
                self.yaw = wrap(add(self.yaw, self.velocity));
                if self.target != NO_TARGET {
                    let after = arc(self.target, self.yaw);
                    if after.abs() < f32::from_bits(0x3fc90fdb) {
                        let before = arc(self.target, previous);
                        if before == 0.0 || after == 0.0 || (before <= 0.0) != (after <= 0.0) {
                            self.yaw = self.target;
                            self.target = NO_TARGET;
                            self.velocity = 0.0;
                        }
                    }
                }
            }
            if friction != 0.0 && !self.accelerated {
                self.velocity = if self.velocity.abs() < friction {
                    0.0
                } else if self.velocity <= 0.0 {
                    add(self.velocity, friction)
                } else {
                    sub(self.velocity, friction)
                };
                if self.velocity == 0.0 && self.target != NO_TARGET {
                    self.yaw = self.target;
                    self.target = NO_TARGET;
                }
            }
            self.accelerated = false;
            self.remainder = sub(self.remainder, 1.0);
        }
    }

    pub fn pose(
        &self,
        target: [f32; 3],
        mut scene: impl FnMut(u32, [f32; 3], [f32; 3]) -> io::Result<(f32, Option<[f32; 3]>)>,
    ) -> io::Result<[f32; 3]> {
        let [cos, sin] = crate::head_look::precious_sincos(self.yaw)?;
        let mut eye = [
            add(target[0], mul(sin, self.radius)),
            0.0,
            add(target[2], mul(cos, self.radius)),
        ];
        let (root_y, cross) = scene(self.flags, target, eye)?;
        let mut height = self.height;
        if self.flags & 2 != 0 {
            if let Some(hit) = cross {
                eye[0] = hit[0];
                eye[2] = hit[2];
                // The cross-line search overwrites the eye probe with the
                // cross point, so the length runs from the target to that
                // point: sub.s all three lanes, VU0 length (vmul.xyz,
                // vadday.x, vmaddz.x) and VSQRT, so the cross point's Y counts.
                let delta = [
                    sub(target[0], hit[0]),
                    sub(target[1], hit[1]),
                    sub(target[2], hit[2]),
                ];
                let length = vsqrt(crate::fall_control::ee::length2([
                    delta[0], delta[1], delta[2], 0.0,
                ]));
                // A bare div.s length/radius: a zero radius gives +/-Fmax,
                // which sub.s/mul.s carry into the height as COP1 words.
                let fraction = div_register(length, self.radius);
                let slack = sub_register(1.0, fraction);
                let scale = sub_register(1.0, mul_register(self.collision_height, slack));
                height = mul_register(height, scale);
            }
        }
        eye[1] = finite(add_register(
            height,
            if self.flags & 1 != 0 {
                root_y
            } else {
                target[1]
            },
        ));
        Ok(eye)
    }
}

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/battle_controls.rs"]
mod battle_controls_tests;

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/orbit_stick_tests.rs"]
mod orbit_stick_tests;
