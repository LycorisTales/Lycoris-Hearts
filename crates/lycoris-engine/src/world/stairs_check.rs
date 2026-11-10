//! CCharaStairsCheckManager (step1_01 r_ChrEventLeave.cpp): class id 0x0E,
//! priority 0x70009800.
//!
//! CGame::TaskStart 3856D0 constructs it at CGame+0x40; Step0 state 0
//! (384F50) adds it to CCharacterManager just before the event-leave manager
//! at +0x44, and TaskEnd 385500 destroys it. It therefore exists exactly while
//! the field task runs (`World::field_active`). CCharacterManager::Run 283500
//! calls CharacterRun 381DC0 per character only with all of mask 0x70000000:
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
/// 382040 and 382060: a difference up to pi/3 or from 2pi/3 qualifies.
const ALONG_LIMIT: f32 = f32::from_bits(0x3f86_0a92);
const AGAINST_LIMIT: f32 = f32::from_bits(0x4006_0a92);
/// The +354/+35C row motion the check accepts (381EC0..381EC8), in groups 0
/// and 2 only (381ED0..381EDC).
const WALK_MOTION: u8 = 2;
/// SwitchMotionEz requests 9 and 10 (3820B0, 3820E4). FldEzMotionData 34FE50
/// maps them to motion 2 in groups 3 and 4, type 1, occurrence 0.
const AGAINST_REQUEST: (u8, u8) = (9, 3);
const ALONG_REQUEST: (u8, u8) = (10, 4);

/// CharacterRun 381DC0 for one admitted, unclipped field character.
pub(super) fn character_run(actor: &mut Actor) -> io::Result<()> {
    // 381DE8..381E04: GetCharacterCollisionClass 282F30.
    if !actor.collision_present {
        return Ok(());
    }
    // 381E10..381E5C: the Move class's FallControl (+0x160) section +0x84.
    if actor
        .fall
        .as_ref()
        .is_some_and(|fall| (2..=6).contains(&fall.section))
    {
        return Ok(());
    }
    // 381E68..381E70: Collision+0x11, byte 1 of the landed payload that
    // CharacterRun_Field 2A2BD4 copies from Background+0x1430. Its no-follow
    // arm zeroes Collision+0x10..0x3F; `land_normal` carries that clear.
    if (actor.floor.land_normal >> 8) & 0xff != 1 {
        return Ok(());
    }
    // 381E78..381EB8: CMotionSwitchData (+0x74) row: +354 when its motion
    // byte is set, else +35C when its motion byte is set.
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
    // Row+3 flags and row+4 speed (3820A4..3820A8).
    let (speed, flags) = (row.request.play_speed, row.request.flags);
    // 381F20..381F28: the normal quad Collision+0x30 (+0x38 is z) copied
    // with the payload from Background+0x1450.
    let payload = actor.floor.battle.payload;
    let Some(against) = facing_band(
        f32::from_bits(payload[8]),
        f32::from_bits(payload[10]),
        handler_yaw(actor),
    ) else {
        return Ok(());
    };
    // 382078..3820EC: request 9 needs slot 0's group-3 attribute bits; it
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

/// 381F20..382070: the floor heading atan2f(n.z, n.x) against the facing
/// heading pi/2 - yaw, both fmodf'd into [0, 2pi) and their difference folded
/// into [0, pi]. `None` strictly between pi/3 and 2pi/3; otherwise whether the
/// difference passes pi/2 (382078..38208C).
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
    // 382028..382050: the sign the fold tracks is cleared by abs.s.
    let difference = f32::from_bits(difference.to_bits() & 0x7fff_ffff);
    (le(difference, ALONG_LIMIT) || le(AGAINST_LIMIT, difference)).then(|| lt(HALF_PI, difference))
}

/// GetCharaRotate2 28A3E0: CQuaternion::ToEuler 1EA360 of the handler's
/// +0x30, the facing times the body slope (parent-relative when attached).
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

/// CMotionSwitchData+334[0] byte `group`, bits 0..1 (382094, 3820C8). The
/// CFldMotionAtrb::Init 2BC360..2BC3DC (CBtlMotionAtrb 2BC098..2BC118) sets
/// them when IsAnimOn 28D760(0, -1, group * stride + 4), else + 3, finds a
/// Kods entry in slot 0's set as attached. Like CheckFallStart's attribute,
/// the bytes are read from the slot's live source; a null attribute pointer,
/// a slot 0 that no longer holds a kind 1/3 set or no source counts as clear.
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
        // IsAnimOn's `andi a3, 0xff` index; GetKodsAddress takes twice it.
        let index = (u32::from(group) * stride + motion) & 0xff;
        if kods_entry_present(source, index * 2)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// GetKodsAddress 304DD0 is not -1: the Kods magic, `entry` below the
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

/// SwitchMotionEz 2BB790 with priority 0. SetMSActiveSlotByType 2BB8E0 picks
/// the first type-1 slot (else 2BB7E4 stores slot 0) before SwitchMotionGrp
/// 2BB6C0 offers the +354 row, kept unless a higher-priority row is pending.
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
    // Without a field or battle set in that slot the port has no processor
    // to address the row by; it is not offered.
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
