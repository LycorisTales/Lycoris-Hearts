//! Command2A/mode4: retained native capture, priority producer and Move-tail consumer.
use super::{EventAssets, World};
use crate::{
    actors::{Actor, ActorId},
    commands::{
        actor_requests::{ConnectRotate, ConnectTarget, MoveConnect},
        actor_semantics::NodeName,
    },
    movement::{
        RotateCapture,
        connect::{
            CaptureSample, CaptureTarget, ConnectOutcome, MovementConnect, native_name,
            set_priority,
        },
    },
    placement::Posture,
};
use std::io;

pub(super) fn apply_connect_outcome(actor: &mut Actor, outcome: ConnectOutcome) {
    match outcome {
        ConnectOutcome::Idle => {}
        ConnectOutcome::Disconnected { priority_delta } => {
            actor.run_priority = set_priority(actor.run_priority, -i32::from(priority_delta), true);
            actor.fall_character_bits &= !(1 << 10);
        }
        ConnectOutcome::Position(position) => {
            // USA298E08 invokes SetCharaDifferPosition28B2B0, not an immediate teleport.
            let root = if actor.data_attached {
                actor.local_position().as_array()
            } else {
                [0.0; 3]
            };
            let delta = std::array::from_fn(|lane| position[lane] - root[lane]);
            if actor.render.differential_motion && actor.data_attached {
                // 28B2F8..28B3C4 inverts the handler's +0x90 (slope included).
                actor.animation.root_delta = crate::dynamics::transform_direction(
                    &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                    delta,
                );
                actor.animation.root_delta_world_space = false;
            } else {
                actor.animation.root_delta = delta;
                actor.animation.root_delta_world_space = true;
            }
            actor.animation.root_delta_native_frame = true;
        }
    }
}

pub(super) fn connect_incoming_differ(actor: &Actor) -> [f32; 3] {
    if actor.render.differential_motion
        && actor.data_attached
        && !actor.animation.root_delta_world_space
    {
        // BodyRotateProcess 29ECD0 reads +0x10 through the handler's matrix.
        crate::dynamics::transform_direction(&actor.world_matrix(), actor.animation.root_delta)
    } else {
        actor.animation.root_delta
    }
}

fn initialize_connect(
    actor: &mut Actor,
    connection: &mut MovementConnect,
    kind: u8,
    target: CaptureTarget,
    target_priority: Option<i8>,
) {
    connection.initialize(kind, target);
    actor.fall_character_bits |= 1 << 10;
    if let Some(priority) = target_priority.filter(|priority| *priority >= actor.run_priority) {
        let wanted = i32::from(priority) + 1;
        connection.params.priority_delta = (wanted - i32::from(actor.run_priority)) as i8;
        actor.run_priority = set_priority(actor.run_priority, wanted, false);
    }
}

impl World {
    /// Native SetConnectTargetCharacter299030 without the separate script
    /// SetTargetObjectName call. Battle SuckStart uses this same Move owner.
    pub(super) fn movement_connect_character(
        &mut self,
        id: ActorId,
        kind: u8,
        number: u32,
        variant: u32,
    ) -> bool {
        let target = CaptureTarget::Character {
            number: number as u16,
            variant: variant as u16,
        };
        let priority = self
            .actors
            .find(u32::from(number as u16), u32::from(variant as u16))
            .and_then(|target| self.actors.get(target))
            .map(|target| target.run_priority);
        let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.fall.is_some()) else {
            return false;
        };
        let mut connection = actor.movement.connection().clone();
        initialize_connect(actor, &mut connection, kind, target, priority);
        *actor.movement.connection_mut() = connection;
        true
    }

    /// SetConnectType2991B0 restores the CURRENT embedded delta, even when
    /// another native request replaced the connection while a grab was live.
    pub(super) fn movement_connect_stop(&mut self, id: ActorId) -> bool {
        let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.fall.is_some()) else {
            return false;
        };
        let priority_delta = actor.movement.connection_mut().disconnect();
        apply_connect_outcome(actor, ConnectOutcome::Disconnected { priority_delta });
        true
    }

    /// Capture_sub291340 resolves the actual named posed node. Missing nodes do not fall back.
    pub(super) fn movement_connect_capture(
        &mut self,
        assets: &mut dyn EventAssets,
        connection: &MovementConnect,
    ) -> io::Result<Option<CaptureSample>> {
        if !connection.capture_active {
            return Ok(None);
        }
        self.movement_connect_target(assets, connection.target, &connection.name)
    }

    /// Capture_sub 291340 for one target; the head-look option capture shares it.
    pub(super) fn movement_connect_target(
        &mut self,
        assets: &mut dyn EventAssets,
        target: Option<CaptureTarget>,
        name: &[u8; 16],
    ) -> io::Result<Option<CaptureSample>> {
        match target {
            Some(CaptureTarget::Character { number, variant }) => {
                if number == 0 {
                    return Ok(None);
                }
                // Capture_sub 291340 searches through GetCharacterClass2
                // (USA 280EF0), which resolves a 99xx number again.
                let Some(id) = self.find_character(u32::from(number), u32::from(variant)) else {
                    return Ok(None);
                };
                let Some(actor) = self.actors.get(id).filter(|actor| actor.data_attached) else {
                    return Ok(None);
                };
                // Capture_sub 291588 copies the handler's +0x90, slope included.
                let matrix = if name[0] == 0 {
                    Some(actor.world_matrix())
                } else {
                    self.actor_node_matrix(assets, id, name)?
                };
                Ok(matrix.map(|matrix| CaptureSample {
                    matrix,
                    character: Some(id),
                }))
            }
            Some(CaptureTarget::Map) => {
                if name[0] == 0 {
                    return Ok(None);
                }
                let Some(map) = self.map.data_map() else {
                    return Ok(None);
                };
                let matrix = assets.background_node_matrix(
                    map,
                    name,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    &mut self.map.background_pose,
                )?;
                Ok(matrix.map(|matrix| CaptureSample {
                    matrix,
                    character: None,
                }))
            }
            Some(CaptureTarget::Camera) => {
                // SetConnectTargetCamera298F28 selects the background camera,
                // Capture_sub291550 -> MakeMatrixEx291588. Rebuild its current
                // look-at matrix like CTargetObject2699F8, before camera Run;
                // the last published rendering frame may have an older pose.
                let camera = &self.camera_system.system;
                let matrix = crate::camera_runtime::look_at_world(
                    camera.camera_world_position()?,
                    camera.target().world_position(),
                    camera.lens().roll_214,
                )?;
                Ok(Some(CaptureSample {
                    matrix,
                    character: None,
                }))
            }
            None => Ok(None),
        }
    }

    pub(super) fn apply_movement_connect(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        request: &MoveConnect,
    ) -> io::Result<bool> {
        let Some(mut candidate) = self.actors.get(id).filter(|a| a.fall.is_some()).cloned() else {
            return Ok(false); // native GetCharacterMoveClass NULL
        };
        let mut connection = candidate.movement.connection().clone();
        if request.connect_type == 0 {
            let priority_delta = connection.disconnect();
            apply_connect_outcome(
                &mut candidate,
                ConnectOutcome::Disconnected { priority_delta },
            );
        } else {
            if let Some(target) = request.target {
                let capture = match target {
                    ConnectTarget::Character {
                        character: (number, variant),
                    } => CaptureTarget::Character {
                        number: number as u16,
                        variant: variant as u16,
                    },
                    ConnectTarget::Map => CaptureTarget::Map,
                    ConnectTarget::Camera => CaptureTarget::Camera,
                };
                let priority = match capture {
                    CaptureTarget::Character { number, variant } => self
                        .actors
                        .find(u32::from(number), u32::from(variant))
                        .and_then(|target| self.actors.get(target))
                        .map(|target| target.run_priority),
                    _ => None,
                };
                initialize_connect(
                    &mut candidate,
                    &mut connection,
                    request.connect_type,
                    capture,
                    priority,
                );
            }
            let name = request.name.map_or([0; 16], |name| match name {
                NodeName::None => [0; 16],
                NodeName::Inline(name) | NodeName::Default(name) => name,
            });
            // Command2a2D2AAC skips SetTargetObjectName when no name was
            // authored. Retain Camera and named targets across partial updates.
            if request.name.is_some() {
                // SetTargetObjectName captures the OLD name/root first. Failed
                // lookup clears cached_character even if the character exists.
                let sample = self.movement_connect_capture(assets, &connection)?;
                connection.capture(sample)?;
                let target = connection
                    .cached_character
                    .and_then(|id| self.actors.get(id))
                    .map_or(CaptureTarget::Map, |actor| CaptureTarget::Character {
                        number: actor.number as u16,
                        variant: (actor.packed & 0xff) as u16,
                    });
                connection.retarget_name(target, name);
            }
            if let Some(offset) = request.capture_offset {
                let values = offset.as_array();
                if values.iter().any(|v| !v.is_finite()) {
                    return Err(gap(
                        "movement connection offset has exceptional EE arithmetic",
                    ));
                }
                connection.capture_offset = [values[0], values[1], values[2], 0.0];
                connection.capture_local = true;
            }
            let writes = request.written;
            let input = request.params;
            macro_rules! lane {
                ($name:ident) => {
                    if writes.$name {
                        if !input.$name.is_finite() {
                            return Err(gap(
                                "movement connection parameter has exceptional EE arithmetic",
                            ));
                        }
                        connection.params.$name = input.$name;
                    }
                };
            }
            lane!(angle_x);
            lane!(angle_y);
            lane!(rate_b);
            lane!(limit_a);
            lane!(speed_b);
            lane!(limit_b);
            if writes.offset {
                if input.offset.iter().any(|v| !v.is_finite()) {
                    return Err(gap(
                        "movement connection radius has exceptional EE arithmetic",
                    ));
                }
                connection.params.offset = input.offset;
            }
            if writes.field_152 {
                connection.params.field_152 = input.field_152;
            }
            match request.rotate {
                ConnectRotate::None => {}
                ConnectRotate::Stop => {
                    candidate.rotate.reset();
                    candidate.rotate_target = None;
                }
                ConnectRotate::Target => {
                    // SP148 contains a character only for this command's character setup.
                    let target = match request.target {
                        Some(ConnectTarget::Character {
                            character: (number, variant),
                        }) => CaptureTarget::Character {
                            number: number as u16,
                            variant: variant as u16,
                        },
                        _ => CaptureTarget::Map,
                    };
                    let name = native_name(name);
                    let capture = RotateCapture::Node {
                        target,
                        name,
                        offset: [0.0; 3],
                        flags: 0,
                    };
                    let sample = self.movement_connect_target(assets, Some(target), &name)?;
                    if let Some(sample) = sample {
                        let current = candidate.local_posture();
                        candidate
                            .rotate
                            .arm(capture, -1.0, 3, Posture::default(), current);
                        let point = std::array::from_fn(|lane| sample.matrix[lane][3]);
                        let from = if candidate.data_attached {
                            candidate.placement.position.as_array()
                        } else {
                            [0.0; 3]
                        };
                        let (pitch, yaw) = crate::movement::look_at(from, point);
                        candidate.rotate.set_resolved_target(Posture {
                            pitch,
                            yaw,
                            roll: 0.0,
                        });
                        candidate.rotate_target = Some(candidate.rotate.target);
                    } else {
                        // Immediate DoProcess29EA00 clears type1 when Capture fails.
                        candidate.rotate.reset();
                        candidate.rotate_target = None;
                    }
                }
            }
        }
        *candidate.movement.connection_mut() = connection;
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("movement connect actor changed during capture"))? = candidate;
        Ok(true)
    }

    /// Both SC2A's connected look-at and SC2D's named position/posture captures
    /// sample the current hierarchy immediately before the Rotate owner.
    pub(super) fn rotation_capture_stage(
        &mut self,
        assets: &mut dyn EventAssets,
        only: Option<ActorId>,
    ) -> io::Result<()> {
        self.collect_stage_actors(only);
        let ids = std::mem::take(&mut self.stage_ids);
        let result = (|| {
            for id in &ids {
                self.refresh_rotation_capture(assets, *id)?;
            }
            Ok(())
        })();
        self.stage_ids = ids;
        result
    }

    /// SetTargetCharacter29E40C retains the name; Capture_sub291420 resolves
    /// it afresh and291588 composes its render matrix, including the pivot.
    pub(super) fn refresh_rotation_capture(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let Some(RotateCapture::Node {
            target,
            name,
            offset,
            flags,
        }) = actor
            .rotate
            .capture
            .clone()
            .filter(|_| actor.rotate.capture_running())
        else {
            return Ok(());
        };
        let from = if actor.data_attached {
            actor.placement.position.as_array()
        } else {
            [0.0; 3]
        };
        let matrix = match target {
            CaptureTarget::Character { number, variant } => {
                if let Some(target) = self.find_character(u32::from(number), u32::from(variant)) {
                    let node = if name[0] == 0 {
                        NodeName::None
                    } else {
                        NodeName::Inline(name)
                    };
                    let matrix =
                        self.position_character_matrix(assets, target, node, &mut Vec::new())?;
                    // Rotate.SetTargetCharacter29E414..434 enables the native
                    // missing-name root fallback (Capture_sub291430..44C).
                    match matrix {
                        None if name[0] != 0 => self.position_character_matrix(
                            assets,
                            target,
                            NodeName::None,
                            &mut Vec::new(),
                        )?,
                        other => other,
                    }
                } else {
                    None
                }
            }
            _ => {
                let mut sample = self.movement_connect_target(assets, Some(target), &name)?;
                if sample.is_none() && target == CaptureTarget::Map {
                    sample = self.movement_connect_target(
                        assets,
                        Some(target),
                        b"Root\0\0\0\0\0\0\0\0\0\0\0\0",
                    )?;
                }
                sample.map(|sample| sample.matrix)
            }
        };
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("rotation capture actor changed"))?;
        if let Some(matrix) = matrix {
            if flags & 8 != 0 {
                actor.rotate.set_captured_posture(
                    crate::dynamics::quaternion_from_matrix(&matrix),
                    flags & 32 != 0,
                );
            } else {
                let offset = if flags & 16 != 0 {
                    crate::dynamics::transform_direction(&matrix, offset)
                } else {
                    offset
                };
                let point = std::array::from_fn(|lane| matrix[lane][3] + offset[lane]);
                let (pitch, yaw) = crate::movement::look_at(from, point);
                actor.rotate.set_resolved_target(Posture {
                    pitch,
                    yaw,
                    roll: 0.0,
                });
            }
            actor.rotate_target = Some(actor.rotate.target);
        } else {
            // BodyRotateProcess29EAA0 stops capture when its source is absent.
            actor.rotate.reset();
            actor.rotate_target = None;
        }
        Ok(())
    }
}

fn gap(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

#[cfg(test)]
#[path = "../../tests/unit/world/movement_connect.rs"]
mod tests;
