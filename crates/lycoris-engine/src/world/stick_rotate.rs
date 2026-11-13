//! Character rotation type 3: the body faces where the left stick points,
//! camera relative.
//!
//! Command 0x2D operation 6 is the only writer of the 3. The body rotation
//! then replaces the rotation target on every run in which the stick is out
//! by 10 or more; below that the target stays. The run turns the current
//! quaternion to it as it does for type 0. The camera heading follows the
//! pad character control: the camera matrix, its look-at column, atan2f.
use super::{
    World,
    fall_ground::{atan2f, fmodf},
};
use crate::fall_control::ee;

const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
/// 3pi/2.
const THREE_HALF_PI: f32 = f32::from_bits(0x4096_cbe4);
const TAU: f32 = f32::from_bits(0x40c9_0fdb);
/// The stick radius under which the target is left alone.
const DEAD_ZONE: f32 = 10.0;
/// The pad reader's radius clamp.
const RADIUS_LIMIT: f32 = 90.0;

/// The pad reader's left-stick polar form: the angle atan2f(y, x) and the
/// radius min(sqrt(x*x + y*y), 90).
pub fn stick_polar(stick: [f32; 2]) -> (f32, f32) {
    let [x, y] = stick;
    let radius = ee::sqrt(ee::add(ee::mul(x, x), ee::mul(y, y)));
    let radius = if ee::lt(radius, RADIUS_LIMIT) {
        radius
    } else {
        RADIUS_LIMIT
    };
    (atan2f(y, x), radius)
}

/// The body rotation's yaw: the Y of the Euler triple (0, yaw, 0) that
/// becomes the target quaternion. `look_x`/`look_z` are the camera look-at
/// lanes; `analog` is the pad's analog mode, without which the radius and
/// the angle both read 0. `None` leaves the target alone.
pub fn target_yaw(look_x: f32, look_z: f32, stick: [f32; 2], analog: bool) -> Option<f32> {
    let (angle, radius) = if analog {
        stick_polar(stick)
    } else {
        (0.0, 0.0)
    };
    // Inside the dead zone the target stays.
    if ee::lt(radius, DEAD_ZONE) {
        return None;
    }
    // 3pi/2 - atan2f(look.z, look.x), fmodf'd into [0, 2pi).
    let mut camera = fmodf(ee::sub(THREE_HALF_PI, atan2f(look_z, look_x)), TAU);
    if ee::lt(camera, 0.0) {
        camera = ee::add(camera, TAU);
    }
    // angle + (camera - pi/2).
    Some(ee::add(angle, ee::sub(camera, HALF_PI)))
}

impl World {
    /// The type-3 target yaw of this Run, from the camera summary field
    /// control reads and the pad sample the session stores before the Actors
    /// phase.
    pub fn stick_rotate_yaw(&self) -> Option<f32> {
        let pad = self.battle.pad;
        // The camera matrix, then its look-at (column 2 of the camera
        // matrix), x and z.
        let [look_x, look_z] = super::field_control_runtime::camera_look_xz(
            self.camera.position.as_array(),
            self.camera.target.as_array(),
        );
        target_yaw(look_x, look_z, pad.native_stick_position(), pad.connected)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/stick_rotate/tests.rs"]
mod tests;
