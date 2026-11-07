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
    let camera_radius = if expanded { 80.0 } else { 50.0 };
    let dx = position[0] - eye[0];
    let dz = position[2] - eye[2];
    let radius = walk.radius + camera_radius;
    if dx.mul_add(dx, dz * dz) >= radius * radius {
        return false;
    }
    let bottom = eye[1] + 50.0;
    if position[1] - walk.height >= bottom || position[1] <= bottom - 100.0 {
        return false;
    }
    if walk.kind != 0 {
        return true;
    }
    let (sin, cos) = (-yaw).sin_cos();
    let corners = [
        (walk.half_x, walk.half_z),
        (-walk.half_x, walk.half_z),
        (-walk.half_x, -walk.half_z),
        (walk.half_x, -walk.half_z),
    ]
    .map(|(x, z)| (dx + cos * x - sin * z, dz + sin * x + cos * z));
    (0..4).any(|i| edge_crosses_circle(corners[i], corners[(i + 1) & 3], camera_radius))
        || (0..4).all(|i| {
            let a = corners[i];
            let b = corners[(i + 1) & 3];
            (b.0 - a.0) * -a.1 - (b.1 - a.1) * -a.0 >= 0.0
        })
}

fn edge_crosses_circle(mut a: (f32, f32), mut b: (f32, f32), radius: f32) -> bool {
    let r2 = radius * radius;
    let mut aa = a.0.mul_add(a.0, a.1 * a.1);
    let bb = b.0.mul_add(b.0, b.1 * b.1);
    if aa < r2 {
        if bb < r2 {
            return false;
        }
        std::mem::swap(&mut a, &mut b);
        aa = bb;
    }
    let dx = b.0 - a.0;
    let dz = b.1 - a.1;
    let length2 = dx.mul_add(dx, dz * dz);
    if length2 == 0.0 {
        return false;
    }
    let dot = a.0.mul_add(dx, a.1 * dz);
    let discriminant = dot.mul_add(dot, -length2 * (aa - r2));
    if discriminant < 0.0 {
        return false;
    }
    let t = (-dot - discriminant.sqrt()) / length2;
    t > 0.0 && t < 1.0
}

#[cfg(test)]
#[path = "../tests/unit/character_display/tests.rs"]
mod tests;
