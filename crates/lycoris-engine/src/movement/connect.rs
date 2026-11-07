//! USA CCharacterMove::ConnectProc (2982D0), independently of ordinary Move state.
use super::{ConnectParams, signed_arc, sin_cos};
use crate::{actors::ActorId, dynamics::Matrix};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CaptureTarget {
    Character { number: u16, variant: u16 },
    Map,
    Camera,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CaptureSample {
    pub matrix: Matrix,
    pub character: Option<ActorId>,
}

/// The embedded capture and parameter block, not a second path/Move request.
/// Clear299CD0 preserves these fields. Type0 clears only the type and priority delta.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovementConnect {
    pub kind: u8,
    pub target: Option<CaptureTarget>,
    pub name: [u8; 16],
    pub capture_offset: [f32; 4],
    pub capture_local: bool,
    pub capture_active: bool,
    pub captured_matrix: Matrix,
    pub captured_position: [f32; 3],
    pub cached_character: Option<ActorId>,
    pub params: ConnectParams,
    retained: bool,
}

impl Default for MovementConnect {
    fn default() -> Self {
        Self {
            kind: 0,
            target: None,
            name: [0; 16],
            capture_offset: [0.0; 4],
            capture_local: false,
            capture_active: false,
            captured_matrix: crate::dynamics::IDENTITY,
            captured_position: [0.0; 3],
            cached_character: None,
            params: ConnectParams::init(),
            retained: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConnectFrame {
    pub sample: Option<CaptureSample>,
    pub self_position: [f32; 3],
    /// Current Character+10, transformed by its handler quaternion when bit17 is set.
    pub incoming_differ: [f32; 3],
    pub sync: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ConnectOutcome {
    Idle,
    Disconnected { priority_delta: i8 },
    Position([f32; 3]),
}

impl MovementConnect {
    /// SetConnectTarget*299030/298F80/298EE0 initializes BEFORE setting the capture.
    pub fn initialize(&mut self, kind: u8, target: CaptureTarget) {
        *self = Self {
            kind,
            target: Some(target),
            capture_active: true,
            retained: true,
            ..Self::default()
        };
    }

    /// Capture2918D0 clears the cached character on every failed node/root lookup.
    pub fn capture(&mut self, sample: Option<CaptureSample>) -> io::Result<bool> {
        if !self.capture_active {
            return Ok(false);
        }
        let matrix = sample.map_or(crate::dynamics::IDENTITY, |sample| sample.matrix);
        if matrix.iter().flatten().any(|v| !v.is_finite()) {
            return Err(gap("movement capture matrix has exceptional EE arithmetic"));
        }
        let offset = [
            self.capture_offset[0],
            self.capture_offset[1],
            self.capture_offset[2],
        ];
        let position = if self.capture_local {
            crate::dynamics::transform_point(&matrix, offset)
        } else {
            std::array::from_fn(|lane| matrix[lane][3] + offset[lane])
        };
        finite3(position, "movement capture position")?;
        self.captured_matrix = matrix;
        self.captured_position = position;
        self.cached_character = sample.and_then(|sample| sample.character);
        Ok(sample.is_some())
    }

    /// SetTargetObjectName298E40 retargets after capturing the old target.
    pub fn retarget_name(&mut self, target: CaptureTarget, name: [u8; 16]) {
        self.target = Some(target);
        self.name = native_name(name);
        self.capture_active = true; // duration1 plus continuous bit7
        self.captured_matrix = crate::dynamics::IDENTITY;
        self.cached_character = None;
        self.retained = true;
    }

    pub fn disconnect(&mut self) -> i8 {
        self.kind = 0;
        let delta = self.params.priority_delta;
        self.params.priority_delta = 0;
        delta
    }

    #[must_use]
    pub fn has_retained_state(&self) -> bool {
        self.retained
    }

    /// USA298320..3F0 has an asymmetric rate ramp: negative gaps snap immediately.
    pub fn process(&mut self, frame: ConnectFrame) -> io::Result<ConnectOutcome> {
        if self.kind == 0 {
            return Ok(ConnectOutcome::Idle);
        }
        if !self.capture(frame.sample)? {
            return Ok(ConnectOutcome::Disconnected {
                priority_delta: self.disconnect(),
            });
        }
        finite3(frame.self_position, "movement connection self position")?;
        finite3(frame.incoming_differ, "movement connection differ")?;
        if !frame.sync.is_finite() {
            return Err(gap(
                "movement connection sync has exceptional EE arithmetic",
            ));
        }
        let p = &mut self.params;
        for value in [
            p.angle_x, p.angle_y, p.rate_a, p.rate_b, p.limit_a, p.speed_a, p.speed_b, p.limit_b,
        ] {
            if !value.is_finite() {
                return Err(gap(
                    "movement connection parameters have exceptional EE arithmetic",
                ));
            }
        }
        finite3(
            [p.offset[0], p.offset[1], p.offset[2]],
            "movement connection radius",
        )?;
        p.rate_a = ramp(p.rate_a, p.rate_b, p.limit_a, frame.sync);
        p.speed_a = ramp(p.speed_a, p.speed_b, p.limit_b, frame.sync);
        let own = if p.field_152 == 1 {
            std::array::from_fn(|lane| frame.self_position[lane] + frame.incoming_differ[lane])
        } else {
            frame.self_position
        };
        let goal = self.captured_position;
        let reference = crate::dynamics::transform_point(
            &self.captured_matrix,
            [p.offset[0], p.offset[1], p.offset[2]],
        );
        let yaw = angle(
            (goal[0] - reference[0]).atan2(goal[2] - reference[2]),
            (goal[0] - own[0]).atan2(goal[2] - own[2]),
            p.angle_x,
        );
        let pitch_to = |point: [f32; 3]| {
            let x = goal[0] - point[0];
            let z = goal[2] - point[2];
            (goal[1] - point[1]).atan2((x * x + z * z).sqrt())
        };
        let pitch = angle(pitch_to(reference), pitch_to(own), p.angle_y);
        let mut radius = length([p.offset[0], p.offset[1], p.offset[2]]);
        if self.kind == 2 {
            radius = radius.min(length(std::array::from_fn(|lane| own[lane] - goal[lane])));
        }
        let mut desired = goal;
        // USA298A70 skips both SCE sin/cos calls when the radius is exactly zero.
        if radius != 0.0 {
            let (pitch_sin, pitch_cos) = sin_cos(pitch);
            let (yaw_sin, yaw_cos) = sin_cos(wrap(super::CONNECT_ANGLE_LIMIT + yaw));
            let z = radius * pitch_cos;
            desired[0] += z * yaw_sin;
            desired[1] += -(radius * pitch_sin);
            desired[2] += z * yaw_cos;
        }
        let result = if self.kind == 3 {
            let gain = frame.sync * p.rate_a;
            let damping = frame.sync * p.speed_a;
            for lane in 0..3 {
                let force = (desired[lane] - own[lane]) * gain;
                let drag = p.second[lane] * damping;
                p.second[lane] += force - drag;
            }
            // USA298CAC stores the force quad's W, not the damping quad's W.
            p.second[3] = gain;
            std::array::from_fn(|lane| own[lane] + p.second[lane] * frame.sync)
        } else if self.kind == 4 {
            // USA298D80..DE0 deliberately has no gfSync multiplication here.
            std::array::from_fn(|lane| own[lane] + (desired[lane] - own[lane]) * p.rate_a)
        } else {
            desired
        };
        finite3(result, "movement connection output")?;
        Ok(ConnectOutcome::Position(result))
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.retained));
        word(u32::from(self.kind));
        match self.target {
            None => word(0),
            Some(CaptureTarget::Character { number, variant }) => {
                word(1);
                word(u32::from(number));
                word(u32::from(variant));
            }
            Some(CaptureTarget::Map) => word(2),
            Some(CaptureTarget::Camera) => word(3),
        }
        for bytes in self.name.as_chunks::<4>().0 {
            word(u32::from_le_bytes(*bytes));
        }
        word(u32::from(self.capture_active));
        word(u32::from(self.capture_local));
        for value in self
            .capture_offset
            .into_iter()
            .chain(self.captured_matrix.into_iter().flatten())
            .chain(self.captured_position)
            .chain(self.params.offset)
            .chain(self.params.second)
            .chain([
                self.params.angle_x,
                self.params.angle_y,
                self.params.rate_a,
                self.params.rate_b,
                self.params.limit_a,
                self.params.speed_a,
                self.params.speed_b,
                self.params.limit_b,
            ])
        {
            word(value.to_bits());
        }
        word(self.params.priority_delta as i32 as u32);
        word(u32::from(self.params.field_152));
        match self.cached_character {
            Some(actor) => {
                word(1);
                word(u32::from(actor.index));
                word(actor.generation);
            }
            None => word(0),
        }
    }
}

/// USA280DD0 accepts exactly -100..=100; the requested delta is still retained.
pub fn set_priority(current: i8, value: i32, relative: bool) -> i8 {
    let value = if relative {
        i32::from(current) + value
    } else {
        value
    };
    if (-100..=100).contains(&value) {
        value as i8
    } else {
        current
    }
}

pub fn native_name(name: [u8; 16]) -> [u8; 16] {
    let mut result = [0; 16];
    for lane in 0..15 {
        if name[lane] == 0 {
            break;
        }
        result[lane] = name[lane];
    }
    result
}

fn ramp(current: f32, target: f32, limit: f32, sync: f32) -> f32 {
    let gap = target - current;
    let step = limit * sync;
    if limit > 0.0 && step < gap {
        if gap < 0.0 {
            current - step
        } else {
            current + step
        }
    } else {
        target
    }
}
fn wrap(angle: f32) -> f32 {
    let value = angle % std::f32::consts::TAU;
    if value < 0.0 {
        value + std::f32::consts::TAU
    } else {
        value
    }
}
fn angle(base: f32, current: f32, limit: f32) -> f32 {
    if limit >= super::CONNECT_ANGLE_LIMIT {
        return current;
    }
    if limit <= 0.0 {
        return base;
    }
    let difference = signed_arc(base, current);
    if difference.abs() >= limit {
        if difference < 0.0 {
            base - limit
        } else {
            base + limit
        }
    } else {
        current
    }
}
fn length(v: [f32; 3]) -> f32 {
    ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt()
}
fn finite3(v: [f32; 3], what: &str) -> io::Result<()> {
    if v.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(gap(what))
    }
}
fn gap(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

#[cfg(test)]
#[path = "../../tests/unit/movement/connect.rs"]
mod tests;
