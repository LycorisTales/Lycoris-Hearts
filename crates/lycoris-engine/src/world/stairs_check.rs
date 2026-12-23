//! The character stairs check manager: class id 0x0E, priority 0x70009800.
//!
//! The field task constructs it at its start, adds it to the character
//! manager just before the event-leave manager, and destroys it at its end, so
//! it exists exactly while the field task runs (`World::field_active`). The
//! character manager runs it per character only with all of mask 0x70000000:
//! handler attached, not clipped out, not halted. It draws no random number
//! and returns 0, so the walk continues to the next manager.
use super::fall_ground::{atan2f, fmodf};
use crate::{
    actors::Actor,
    animation_driver::AnimationDriver,
    animation_request_scheduler::{active_resolution, ez_active_slot},
    fall_control::MotionGroupRequest,
};
use std::io;

const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);
const PI: f32 = f32::from_bits(0x4049_0fdb);
const TAU: f32 = f32::from_bits(0x40c9_0fdb);
/// A difference up to pi/3 or from 2pi/3 qualifies.
const ALONG_LIMIT: f32 = f32::from_bits(0x3f86_0a92);
const AGAINST_LIMIT: f32 = f32::from_bits(0x4006_0a92);
/// The motion-switch row motion the check accepts, in groups 0 and 2 only.
const WALK_MOTION: u8 = 2;
/// Easy motion-switch requests 9 and 10; the field easy-motion table maps them
/// to motion 2 in groups 3 and 4, type 1, occurrence 0.
const AGAINST_REQUEST: (u8, u8) = (9, 3);
const ALONG_REQUEST: (u8, u8) = (10, 4);

/// The stairs check's Run for one active, unclipped field character.
pub(super) fn character_run(actor: &mut Actor) -> io::Result<()> {
    // The character's collision class.
    if !actor.collision_present {
        return Ok(());
    }
    // The Move class's fall control section.
    if actor
        .fall
        .as_ref()
        .is_some_and(|fall| (2..=6).contains(&fall.section))
    {
        return Ok(());
    }
    // Mod feature `kh2-combo`: a jump hovers with the landscape follow off.
    if actor.fall.as_ref().is_some_and(|fall| fall.section == 11) && actor.floor.attribute & 2 == 0
    {
        return Ok(());
    }
    // Byte 1 of the landed collision payload the field character run copies
    // from the background. Its no-follow arm zeroes the payload; `land_normal`
    // carries that clear.
    if (actor.floor.land_normal >> 8) & 0xff != 1 {
        return Ok(());
    }
    // The motion-switch data's row: the first row when its motion byte is set,
    // else the second row when its motion byte is set.
    let animation = &actor.animation;
    let Some(row) = animation
        .field_immediate
        .as_ref()
        .map(|(_, row)| row)
        .into_iter()
        .chain(animation.field_lasting.as_ref())
        .find(|row| row.resolution.motion != 0)
    else {
        return Ok(());
    };
    if row.resolution.motion != WALK_MOTION || !matches!(row.resolution.group, 0 | 2) {
        return Ok(());
    }
    // Row byte 3 flags and row byte 4 speed.
    let (speed, flags) = (row.request.play_speed, row.request.flags);
    // The collision normal quad (z at +8), copied with the payload from the
    // background.
    let payload = actor.floor.battle.payload;
    let Some(against) = facing_band(
        f32::from_bits(payload[8]),
        f32::from_bits(payload[10]),
        handler_yaw(actor),
    ) else {
        return Ok(());
    };
    // Request 9 needs slot 0's group-3 attribute bits; it
    // falls through to request 10 on group 4's bits.
    let (request, group) = if against && slot0_group_moves(actor, AGAINST_REQUEST.1)? {
        AGAINST_REQUEST
    } else if slot0_group_moves(actor, ALONG_REQUEST.1)? {
        ALONG_REQUEST
    } else {
        return Ok(());
    };
    switch_motion_ez(actor, request, group, speed, flags)
}

/// The floor heading atan2f(n.z, n.x) against the facing heading pi/2 - yaw,
/// both fmodf'd into [0, 2pi) and their difference folded into [0, pi].
/// `None` strictly between pi/3 and 2pi/3; otherwise whether the difference
/// passes pi/2.
fn facing_band(normal_x: f32, normal_z: f32, yaw: f32) -> Option<bool> {
    use crate::fall_control::ee::{add, le, lt, sub};
    let wrap = |angle: f32| {
        let angle = fmodf(angle, TAU);
        if lt(angle, 0.0) {
            add(angle, TAU)
        } else {
            angle
        }
    };
    let floor = wrap(atan2f(normal_z, normal_x));
    let facing = wrap(sub(HALF_PI, yaw));
    let mut difference = sub(facing, floor);
    if lt(difference, 0.0) {
        difference = sub(floor, facing);
    }
    if lt(PI, difference) {
        difference = sub(TAU, difference);
    }
    // The sign the fold tracks is cleared by abs.s.
    let difference = f32::from_bits(difference.to_bits() & 0x7fff_ffff);
    (le(difference, ALONG_LIMIT) || le(AGAINST_LIMIT, difference)).then(|| lt(HALF_PI, difference))
}

/// The Euler yaw of the handler's rotation, the facing times the body slope
/// (parent-relative when attached).
fn handler_yaw(actor: &Actor) -> f32 {
    let quaternion = if actor.attachment.is_none() {
        actor.world_quaternion()
    } else {
        let posture = actor.local_posture();
        let facing = crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll]);
        let slope = actor.rotate.body_slope_quaternion();
        if slope == [0.0, 0.0, 0.0, 1.0] {
            facing
        } else {
            crate::dynamics::quaternion_multiply(facing, slope)
        }
    };
    crate::particles::frame::quaternion_to_euler(quaternion)[1]
}

/// The motion-switch attribute byte `group`, bits 0..1. The motion attribute
/// init (field or battle) sets them when the animation-on test (0, -1,
/// group * stride + 4, else + 3) finds a Kods entry in slot 0's set as
/// attached. Like the fall start's attribute, the bytes are read from the
/// slot's live source; a null attribute pointer, a slot 0 that no longer
/// holds a kind 1/3 set or no source counts as clear.
fn slot0_group_moves(actor: &Actor, group: u8) -> io::Result<bool> {
    if actor.animation.motion_attributes[0].is_none() {
        return Ok(false);
    }
    let Some(set) = actor.animation_sets[0] else {
        return Ok(false);
    };
    let stride = match (set >> 10) & 0xff {
        1 => 30,
        3 => 50,
        _ => return Ok(false),
    };
    let precreated = actor.animation.precreated_sources[0].as_ref();
    let Some(source) = actor.animation.loaded_sources[0]
        .as_ref()
        .or_else(|| precreated.map(|table| table.source()))
    else {
        return Ok(false);
    };
    for motion in [4, 3] {
        // The animation-on test's `andi a3, 0xff` index; the Kods lookup takes
        // twice it.
        let index = (u32::from(group) * stride + motion) & 0xff;
        if kods_entry_present(source, index * 2)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The Kods address lookup is not -1: the Kods magic, `entry` below the
/// count, and a width-0/1 slot that is not its sentinel.
fn kods_entry_present(source: &[u8], entry: u32) -> io::Result<bool> {
    if source.get(..4) != Some(&b"Kods"[..]) {
        return Ok(false);
    }
    let read = |offset: usize, width: usize| {
        source
            .get(offset..offset + width)
            .map(|bytes| {
                bytes
                    .iter()
                    .rev()
                    .fold(0u32, |word, &byte| (word << 8) | u32::from(byte))
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Kods table lies past the attached set data",
                )
            })
    };
    let control = read(4, 4)?;
    if entry >= control & 0xffff {
        return Ok(false);
    }
    let entry = entry as usize;
    Ok(match (control >> 20) & 3 {
        0 => read(8 + entry * 4, 4)? != u32::MAX,
        1 => read(8 + entry * 2, 2)? != 0xffff,
        _ => true,
    })
}

/// An easy motion switch with priority 0: the first type-1 slot is made active
/// (else slot 0) before the group switch offers the first row, kept unless a
/// higher-priority row is pending.
fn switch_motion_ez(
    actor: &mut Actor,
    request: u8,
    group: u8,
    speed: f32,
    flags: u8,
) -> io::Result<()> {
    let slot = match ez_active_slot(&actor.animation_sets, request) {
        Some((slot, _)) => slot,
        None => 0,
    };
    actor.animation.motion_active_slot = slot;
    // Without a field or battle set in that slot there is no processor to
    // address the row by; it is not offered.
    let resolution = active_resolution(slot, &actor.animation_sets, WALK_MOTION, group);
    if resolution.is_none() {
        return Ok(());
    }
    let row = MotionGroupRequest {
        motion: WALK_MOTION,
        group,
        priority: 0,
        speed,
        flags,
    };
    AnimationDriver::queue_motion_group_actor(actor, row)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facing_band_splits_along_across_and_against() {
        // Floor heading 0; facing heading pi/2 - yaw.
        assert_eq!(facing_band(1.0, 0.0, HALF_PI), Some(false));
        assert_eq!(facing_band(1.0, 0.0, 0.0), None);
        assert_eq!(facing_band(1.0, 0.0, -HALF_PI), Some(true));
    }
}
