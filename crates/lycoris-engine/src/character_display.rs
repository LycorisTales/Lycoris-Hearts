#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CharacterWalk {
    pub height: f32,
    pub radius: f32,
    pub half_x: f32,
    pub half_z: f32,
    /// 0 box, 1 cylinder.
    pub kind: u8,

    pub centre_x: f32,

    pub centre_z: f32,
}

impl CharacterWalk {
    /// The same record as [`crate::movement::WalkVolume`].
    #[must_use]
    pub fn volume(self) -> crate::movement::WalkVolume {
        crate::movement::WalkVolume {
            centre_x: self.centre_x,
            height: self.height,
            centre_z: self.centre_z,
            radius: self.radius,
            half_x: self.half_x,
            half_z: self.half_z,
            box_shape: self.kind == 0,
        }
    }
}

/// Four qwords cover the display manager's 196 character slots.
pub type InstantBits = [u64; 4];

#[must_use]
pub fn set_instant_mode() -> InstantBits {
    [u64::MAX, u64::MAX, u64::MAX, 0x0f]
}

pub fn take_instant(bits: &mut InstantBits, slot: usize) -> bool {
    if slot >= 196 {
        return false;
    }
    let word = slot / 64;
    let bit = slot % 64;
    let mask = 1u64 << bit;
    let Some(value) = bits.get_mut(word) else {
        return false;
    };
    let pending = *value & mask != 0;
    *value &= !mask;
    pending
}

/// Programmable colour slot 2's camera fade.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraFade {
    pub value: f32,
    start: f32,
    target: f32,
    elapsed: f32,
    duration: f32,
    active: bool,
}

impl Default for CameraFade {
    fn default() -> Self {
        Self {
            value: 1.0,
            start: 1.0,
            target: 1.0,
            elapsed: 0.0,
            duration: 0.0,
            active: false,
        }
    }
}

impl CameraFade {
    pub fn advance(&mut self, sync: f32) -> bool {
        if !self.active {
            return false;
        }
        self.elapsed += sync;
        let t = if self.duration <= 0.0 {
            1.0
        } else {
            (self.elapsed / self.duration).clamp(0.0, 1.0)
        };
        self.value = self.start + (self.target - self.start) * t;
        if t >= 1.0 {
            self.active = false;
        }
        self.active
    }

    pub fn set_hidden(&mut self, hidden: bool, instant: bool) {
        let target = if hidden { 0.0 } else { 1.0 };
        if self.value == target {
            return;
        }

        if instant {
            self.value = target;
            self.start = target;
            self.target = target;
            self.elapsed = 0.0;
            self.duration = 0.0;
            self.active = false;
            return;
        }
        self.start = self.value;
        self.target = target;
        self.elapsed = 0.0;
        self.duration = 6.0;
        self.active = true;
    }
}

pub fn camera_intersects(
    walk: CharacterWalk,
    position: [f32; 3],
    yaw: f32,
    eye: [f32; 3],
    expanded: bool,
) -> bool {
    use crate::{fall_control::ee, movement::chr_collision as collision};
    let camera_radius = if expanded { 80.0 } else { 50.0 };
    let dx = ee::sub(position[0], eye[0]);
    let dz = ee::sub(position[2], eye[2]);
    let radius = ee::add(walk.radius, camera_radius);
    if !ee::lt(
        ee::add(ee::mul(dx, dx), ee::mul(dz, dz)),
        ee::mul(radius, radius),
    ) {
        return false;
    }
    let bottom = ee::add(eye[1], 50.);
    if !ee::lt(ee::sub(position[1], walk.height), bottom)
        || ee::le(position[1], ee::sub(bottom, 100.))
    {
        return false;
    }
    if walk.kind != 0 {
        return true;
    }
    let angle = collision::wrap_angle(ee::sub(std::f32::consts::TAU, yaw));
    let corners =
        collision::create_collision_square(walk.volume(), [position[0], position[2]], angle);
    let centre = [eye[0], eye[2]];
    (0..4).any(|i| {
        collision::is_cross_line_and_circle(corners[i], corners[(i + 1) & 3], centre, camera_radius)
            .is_some()
    }) || collision::is_point_in_square(&corners, centre)
}

#[cfg(test)]
#[path = "../tests/unit/character_display/tests.rs"]
mod tests;
