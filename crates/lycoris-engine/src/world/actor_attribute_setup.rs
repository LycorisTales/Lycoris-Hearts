//! Command31 (USA2D0E30) writes into the selected model's live RCAD block and
//! the character's own walk-collision record.

use super::{EventAssets, World};
use crate::{
    actors::{Actor, ActorId, InteractionBounds},
    commands::actor_requests::{AttributeSetup, AttributeValue},
};
use std::io;

/// One RCAD field a Command31 write lands on, as this session holds it.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
enum RcadField {
    /// +0A bits1..3, the head-look joint count (2D0EDC..2D0F04).
    Joints(u8),
    /// +64.., the head-look joint weights (2D0F88..2D0F9C).
    Weight(usize, f32),
    /// +80 / +84 / +88, the clamps CalcLookDirection reads live
    /// (29CB88..29CBD0).
    PitchMin(f32),
    PitchMax(f32),
    Yaw(f32),
    /// +0C, the default rotation speed read live at 29DD28.
    RotationSpeed(f32),
    /// +10, the movement angle limit read live at 29F560.
    AngleLimit(f32),
    /// +92..+9A, the interaction halfwords (2D1074..2D10A4).
    Bounds(InteractionBounds),
    /// +0B bit6, which ChrGroundEffectRun tests before the sound (294ED8).
    GroundSoundOff(bool),
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn rcad_fields(request: &AttributeSetup) -> io::Result<Vec<RcadField>> {
    let mut fields = Vec::with_capacity(request.writes.len());
    let mut lanes = [None; 5];
    for write in &request.writes {
        let field = match (write.offset, write.value, write.indirect) {
            (
                0x0A,
                AttributeValue::Field {
                    shift: 1,
                    mask: 7,
                    value,
                },
                false,
            ) => RcadField::Joints(value),
            (offset @ 0x64..=0x7C, AttributeValue::F32(value), false) if offset % 4 == 0 => {
                RcadField::Weight(usize::from((offset - 0x64) / 4), value)
            }
            (0x80, AttributeValue::F32(value), false) => RcadField::PitchMin(value),
            (0x84, AttributeValue::F32(value), false) => RcadField::PitchMax(value),
            (0x88, AttributeValue::F32(value), false) => RcadField::Yaw(value),
            (0x0C, AttributeValue::F32(value), false) => RcadField::RotationSpeed(value),
            (0x10, AttributeValue::F32(value), false) => RcadField::AngleLimit(value),
            // 2D0FFC: +8C has no reader in step0_00 or step1_02.
            (0x8C, AttributeValue::F32(_), false) => continue,
            // 2D1048..2D104C: the halfword at RCAD+[RCAD+14] is the CHRFM
            // blink base. CFaceMorphTotalControl::Init copies it (2B0198) only
            // while a model attaches, which also decodes a fresh RCAD, so no
            // reader observes the write.
            (0x14, AttributeValue::U16(_), true) => continue,
            (offset @ 0x92..=0x9A, AttributeValue::U16(value), false) if offset % 2 == 0 => {
                // The native handler stores raw u16 (2D1074..2D10A4), while
                // the interaction consumer loads signed halfwords. Every i16
                // is exact in this already-prepared floating-point view.
                lanes[usize::from((offset - 0x92) / 2)] = Some(f32::from(value as i16));
                continue;
            }
            (
                0x0B,
                AttributeValue::Field {
                    shift: 6,
                    mask: 1,
                    value,
                },
                false,
            ) => RcadField::GroundSoundOff(value != 0),
            _ => return Err(invalid("Command31 write has no native RCAD field")),
        };
        fields.push(field);
    }
    if lanes.iter().any(Option::is_some) {
        let [
            Some(radius),
            Some(min_y),
            Some(max_y),
            Some(offset_x),
            Some(offset_z),
        ] = lanes
        else {
            return Err(invalid(
                "Command31 bit9 does not contain five native halfword writes",
            ));
        };
        fields.push(RcadField::Bounds(InteractionBounds {
            radius,
            min_y,
            max_y,
            offset_x,
            offset_z,
        }));
    }
    Ok(fields)
}

/// One borrower's view of the shared RCAD. Facts this session never resolved
/// stay unresolved rather than gaining a partial record.
fn apply_rcad_field(actor: &mut Actor, field: RcadField) {
    match field {
        RcadField::Joints(value) => {
            if let Some(look) = actor.look_attributes.as_mut() {
                look.joints = value;
            }
        }
        RcadField::Weight(index, value) => {
            if let Some(weight) = actor
                .look_attributes
                .as_mut()
                .and_then(|look| look.weights.get_mut(index))
            {
                *weight = value;
            }
        }
        RcadField::PitchMin(value) => {
            if let Some(look) = actor.look_attributes.as_mut() {
                look.limits.pitch_min = value;
            }
        }
        RcadField::PitchMax(value) => {
            if let Some(look) = actor.look_attributes.as_mut() {
                look.limits.pitch_max = value;
            }
        }
        RcadField::Yaw(value) => {
            if let Some(look) = actor.look_attributes.as_mut() {
                look.limits.yaw = value;
            }
        }
        RcadField::RotationSpeed(value) => actor.default_rotation_speed = Some(value),
        RcadField::AngleLimit(value) => actor.movement_angle_limit = Some(value),
        RcadField::Bounds(bounds) => actor.interaction_bounds = Some(bounds),
        RcadField::GroundSoundOff(value) => {
            if let Some(attributes) = actor.attributes.as_mut() {
                attributes.ground_sound_flags =
                    (attributes.ground_sound_flags & !0x40) | (u8::from(value) << 6);
            }
        }
    }
}

impl World {
    pub(super) fn apply_actor_attribute_setup(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        request: &AttributeSetup,
    ) -> io::Result<bool> {
        let fields = rcad_fields(request)?;
        let Some(selected) = self.actors.get(actor) else {
            return Ok(false);
        };
        // USA2D0EA0..2D0EB8 follows CCharacter+50 once, then reads +70.
        // The RCAD is shared with native clones, independently of their own
        // collision or animation controllers.
        let owner = if request.through_clone_when_present {
            selected.clone_of.unwrap_or(actor)
        } else {
            actor
        };
        let source = self.actors.get(owner).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Command31 RCAD owner is absent")
        })?;
        if source.attributes.is_none() {
            // Native NULL RCAD refuses at error line0x693; stale clone facts
            // cannot stand in for the selected source pointer.
            self.note_once_dynamic(
                format!(
                    "session.actor.rcad_missing:{}:{}",
                    actor.index, actor.generation
                ),
                "session.actor.engine_error",
                "opcode0x31 has no selected RCAD at handler step0x693 and returns-1".into(),
                Some(0x31),
            );
            return Ok(false);
        }

        for borrower in self.actors.iter_mut() {
            if borrower.id == owner || borrower.clone_of == Some(owner) {
                for field in &fields {
                    apply_rcad_field(borrower, *field);
                }
            }
        }
        // The existing model-facts owner carries the write until model
        // replacement invalidates it; ActorStore checkpoints clone this view.
        // Repeated identical native writes still have a qualified consumer.

        // USA2D1108..2D1244: the walk form addresses the selected character's
        // own CCharacterCollision, not the RCAD owner's.
        if let Some(walk) = request.walk {
            let Some(entry) = self.actors.get(actor) else {
                return Ok(true);
            };
            if walk.resetup {
                // 2D1224: SetupCollisionData (2A2090) rebuilds the record from
                // the model's MoveAtr volume, or leaves none.
                let record = match entry.file {
                    Some(file) => assets.camera_walk_for(file.disk, entry.modelling_selector)?,
                    None => None,
                };
                if let Some(entry) = self.actors.get_mut(actor) {
                    entry.camera_walk = record;
                }
            } else if let Some(record) = self
                .actors
                .get_mut(actor)
                .and_then(|entry| entry.camera_walk.as_mut())
            {
                // 2D1238..2D1244: record +10, +14 and +0C.
                record.half_x = walk.half_x;
                record.half_z = walk.half_z;
                record.radius = walk.radius;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/actor_attribute_setup/tests.rs"]
mod tests;
