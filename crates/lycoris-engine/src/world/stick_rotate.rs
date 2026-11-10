//! CCharacterRotate type 3 (rotate+0x08 == 3): the body faces where the left
//! stick points, camera relative.
//!
//! Command_2d operation 6 (jump table 372BB0 entry 6, 2D1C58..2D1C64) is the
//! only writer of the 3. BodyRotateProcess 29EE30..29EF50 then replaces the
//! rotate's target (+0x20) on every Run in which the stick is out by 10 or
//! more; below that the target stays. Run 29F2E8..29F3A4 turns the current
//! quaternion (+0x30) to it as it does for type 0.
//!
//! The camera heading is CGame::CharacterControlByJoyPad's own sequence
//! (388380..388420): the +0x50/+0x61/+0x51 bytes of the camera system's +0x14
//! object, MakeCameraMatrix 1B4E20, GetCameraLookAt 1B47C0, atan2f.
use super::{
    World,
    fall_ground::{atan2f, fmodf},
};
use crate::fall_control::ee;

const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
/// 29EEB4: 3pi/2.
const THREE_HALF_PI: f32 = f32::from_bits(0x4096_cbe4);
const TAU: f32 = f32::from_bits(0x40c9_0fdb);
/// 29EE58: the stick radius under which the target is left alone.
const DEAD_ZONE: f32 = 10.0;
/// CRadiPad::ReadPad 2BE190: the radius clamp.
const RADIUS_LIMIT: f32 = 90.0;

/// CRadiPad::ReadPad 2BE190..2BE23C for the left stick: the angle atan2f(y, x)
/// stored at pad+0x30 (Radi+0x558) and the radius min(sqrt(x*x + y*y), 90)
/// at pad+0x40 (Radi+0x568).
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

/// BodyRotateProcess 29EE30..29EF50: the Y of the Euler triple (0, yaw, 0)
/// CQuaternion::Euler 1EA830 turns into the target. `look_x`/`look_z` are
/// GetCameraLookAt's lanes; `analog` is pad+0x5A (Radi+0x582), without which
/// the radius and the angle both read 0. `None` leaves the target alone.
pub fn target_yaw(look_x: f32, look_z: f32, stick: [f32; 2], analog: bool) -> Option<f32> {
    let (angle, radius) = if analog {
        stick_polar(stick)
    } else {
        (0.0, 0.0)
    };
    // 29EE58..29EE68.
    if ee::lt(radius, DEAD_ZONE) {
        return None;
    }
    // 29EEA8..29EEF8: 3pi/2 - atan2f(look.z, look.x), fmodf'd into [0, 2pi).
    let mut camera = fmodf(ee::sub(THREE_HALF_PI, atan2f(look_z, look_x)), TAU);
    if ee::lt(camera, 0.0) {
        camera = ee::add(camera, TAU);
    }
    // 29EF40..29EF48: angle + (camera - pi/2).
    Some(ee::add(angle, ee::sub(camera, HALF_PI)))
}

impl World {
    /// The type-3 target yaw of this Run, from the camera summary field
    /// control reads and the pad sample the session stores before the Actors
    /// phase.
    pub fn stick_rotate_yaw(&self) -> Option<f32> {
        let pad = self.battle.pad;
        // 29EE8C..29EEB0: MakeCameraMatrix 1B4E20, then GetCameraLookAt
        // 1B47C0 (column 2 of the camera matrix), x in f13 and z in f12.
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
