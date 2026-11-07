use super::r5900::{add, div, mul, sub};
use crate::movement::AutoRate;
use std::io;
const TAU: f32 = f32::from_bits(0x40c90fdb);
const PI: f32 = f32::from_bits(0x40490fdb);
const NO_TARGET: f32 = -100.0;
pub fn wrap(value: f32) -> f32 {
    let value = value % TAU;
    if value < 0.0 { add(value, TAU) } else { value }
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

fn sqrt(value: f32) -> f32 {
    value.sqrt()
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
        // 3*pi/2 - atan2(look.z, look.x), then fmod, not atan2(dx,dz):
        // retaining this order matters for the accumulated pan angle.
        self.yaw = wrap(sub(f32::from_bits(0x4096cbe4), (-dz).atan2(-dx)));
        self.target = NO_TARGET;
        self.velocity = 0.0;
    }

    pub fn add_acceleration(&mut self, value: f32) {
        self.velocity = add(self.velocity, value)
            .min(self.limits[0])
            .max(self.limits[1]);
        self.accelerated = true;
    }
    /// CRLHCamera::AddAcceleration(delta,true), USA2C15F0. Reversing orbit
    /// direction clears angular velocity before adding the new acceleration.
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
    /// CRLHCamera::SetRotate(target,accel), USA2C1690. Acceleration is distinct
    /// from the stored friction/limits. A request within its tolerance leaves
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
            let scale = div(
                value,
                sqrt(add(
                    mul(self.radius, self.radius),
                    mul(self.height, self.height),
                )),
            );
            let radius = mul(self.radius, scale);
            let height = mul(self.height, scale);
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
    pub fn advance(&mut self, sync: f32) {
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
                let stopping_steps = div(self.velocity, friction).abs();
                let stopping_distance = mul(0.5, mul(self.velocity, stopping_steps)).abs();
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
                let dx = sub(target[0], hit[0]);
                let dz = sub(target[2], hit[2]);
                let fraction = div(sqrt(add(mul(dx, dx), mul(dz, dz))), self.radius);
                height = mul(
                    height,
                    sub(1.0, mul(self.collision_height, sub(1.0, fraction))),
                );
            }
        }
        eye[1] = add(
            height,
            if self.flags & 1 != 0 {
                root_y
            } else {
                target[1]
            },
        );
        Ok(eye)
    }
}

#[cfg(test)]
#[path = "../tests/unit/camera_runtime/battle_controls.rs"]
mod battle_controls_tests;
