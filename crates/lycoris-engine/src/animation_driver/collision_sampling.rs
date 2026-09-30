//! Selected RTA volume fields addressed by SAF selectors F0..F3.
use super::{ActorAnimation, AnimationDriver, PoseSnapshot};
use crate::{
    actors::{ActorId, ActorStore},
    animation_colour::{ControllerInterface, ControllerTarget, ModelColourState},
    animation_precreate::collision::CollisionRuntimeState,
    world::EventAssets,
};
use std::io;

impl AnimationDriver {
    pub(super) fn prepare_collision_model(
        actors: &mut ActorStore,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get(id) else {
            return Ok(());
        };
        if actor.clone_of.is_some() {
            if let Some(actor) = actors.get_mut(id) {
                actor.animation.collision_fields = CollisionRuntimeState::null_handler();
            }
            return Ok(());
        }
        let Some(file) = actor.file else {
            return Ok(());
        };
        let Some(layout) =
            assets.actor_precreated_collision_layout(file.disk, actor.modelling_selector)?
        else {
            return Ok(());
        };
        let state = CollisionRuntimeState::from_layout((*layout).clone())?;
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.collision_fields = state;
        }
        Ok(())
    }

    pub(super) fn bind_collision_controller(
        animation: &mut ActorAnimation,
        sub: bool,
    ) -> io::Result<()> {
        let Some(colours) = animation.colours.as_ref() else {
            return Ok(());
        };
        animation
            .collision_fields
            .bind_current(colours, sub)
            .map_err(io::Error::other)
    }

    pub(super) fn apply_collision_sample(
        state: &mut CollisionRuntimeState,
        pose: &super::ActorPose,
        sub: bool,
    ) -> io::Result<()> {
        let mut previous = None;
        for &write in pose.collision_writes() {
            if previous.is_some_and(|prior| prior >= (write.track, write.channel)) {
                return Err(io::Error::other(
                    "collision writes out of controller entry order",
                ));
            }
            previous = Some((write.track, write.channel));
            if !state
                .bindings(sub)
                .iter()
                .any(|binding| binding.track == write.track && binding.channel == write.channel)
            {
                continue; // native null entry+8 has no RTA target
            }
            state.apply_write(write, sub).map_err(io::Error::other)?;
        }
        Ok(())
    }

    pub(super) fn freeze_collision_stamps(
        state: &CollisionRuntimeState,
        colours: &ModelColourState,
        snapshot: &mut PoseSnapshot,
        sub: bool,
    ) -> io::Result<()> {
        let tracks = if sub {
            colours.sub_tracks.as_ref()
        } else {
            colours.main_tracks.as_ref()
        };
        let entries = if sub {
            colours.sub_entries.as_ref()
        } else {
            colours.main_entries.as_ref()
        };
        let (Some(tracks), Some(entries)) = (tracks, entries) else {
            return Ok(());
        };
        for entry in entries {
            if entry.interface == ControllerInterface::Absent {
                continue;
            }
            let ControllerTarget::Collision {
                node,
                volume,
                field_offset,
            } = entry.target
            else {
                continue;
            };
            let channel = tracks
                .get(entry.track)
                .and_then(|track| track.channels.get(entry.channel))
                .ok_or_else(|| io::Error::other("collision stamp entry outside tracks"))?;

            if matches!(channel.type_id,
                25..=29 | 36 | 48..=61 | 73..=75 | 79..=188 | 324..=335)
            {
                continue;
            }
            let target = crate::animation_precreate::collision::CollisionResolvedTarget {
                node,
                volume,
                field_offset,
            };
            use lycoris_formats::fas::ControllerClass;
            let stamp = match ControllerClass::for_type(channel.type_id) {
                Some(ControllerClass::VectorLinear | ControllerClass::VectorHermite) => {
                    super::CapturedEntryStamp::Vector(
                        state.checked_vector_at(target).map_err(io::Error::other)?,
                    )
                }
                Some(ControllerClass::FloatLinear | ControllerClass::FloatHermite) => {
                    super::CapturedEntryStamp::Scalar(
                        state.scalar_at(target).map_err(io::Error::other)?,
                    )
                }
                _ => {
                    return Err(io::Error::other(
                        "collision complement stamp class is not a scalar or vector",
                    ));
                }
            };
            snapshot.set_capture_stamp(entry.track, entry.channel, stamp)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/animation_driver/collision_sampling/tests.rs"]
mod tests;
