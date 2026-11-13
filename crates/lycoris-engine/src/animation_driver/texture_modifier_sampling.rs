//! SPF texture animation state at model attach, controller bind, Run and switch.
use super::{ActorAnimation, ActorPose, AnimationDriver, PoseSnapshot};
use crate::{
    actors::{ActorId, ActorStore},
    animation_texture_modifier::{TextureModifierLayout, TextureModifierRuntimeState},
};
use std::io;

impl AnimationDriver {
    pub(super) fn install_texture_modifier_layout(
        actors: &mut ActorStore,
        id: ActorId,
        layout: TextureModifierLayout,
    ) -> io::Result<()> {
        let state = TextureModifierRuntimeState::from_layout(layout)?;
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.texture_modifiers = state;
            actor.animation.retained_uv_shift.clear();
        }
        Ok(())
    }
    pub(super) fn bind_texture_modifier_controller(
        animation: &mut ActorAnimation,
        sub: bool,
    ) -> io::Result<()> {
        let Some(colours) = animation.colours.as_ref() else {
            return Ok(());
        };
        animation
            .texture_modifiers
            .bind_current(colours, sub)
            .map_err(io::Error::other)
    }
    pub(super) fn apply_texture_modifier_sample(
        state: &mut TextureModifierRuntimeState,
        pose: &ActorPose,
        sub: bool,
    ) -> io::Result<()> {
        for write in pose
            .modifier_writes()
            .iter()
            .filter(|write| matches!(write.type_id, 30..=36 | 65..=67 | 76..=78))
        {
            state.apply_write(*write, sub).map_err(io::Error::other)?;
        }
        Ok(())
    }
    pub(super) fn freeze_texture_modifier_stamps(
        state: &TextureModifierRuntimeState,
        colours: &crate::animation_colour::ModelColourState,
        snapshot: &mut PoseSnapshot,
        targets: &[Option<usize>],
        sub: bool,
    ) -> io::Result<()> {
        use crate::animation_colour::ControllerInterface;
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
        if entries.len() != targets.len() {
            return Err(io::Error::other(
                "texture capture entry/target count mismatch",
            ));
        }

        for (entry, target) in entries.iter().zip(targets) {
            let channel = tracks
                .get(entry.track)
                .and_then(|row| row.channels.get(entry.channel))
                .ok_or_else(|| io::Error::other("texture capture entry outside tracks"))?;
            if channel.parameter_kind != 2
                || !matches!(channel.type_id, 30..=36 | 65..=67 | 76..=78)
                || entry.interface == ControllerInterface::Absent
            {
                continue;
            }
            if !state.installed() {
                return Err(io::Error::other("texture capture metadata unavailable"));
            }
            let owner = if let Some(node) = target {
                let mesh = colours
                    .layout
                    .nodes
                    .get(*node)
                    .ok_or_else(|| io::Error::other("texture capture target outside model"))?
                    .object;
                state
                    .layout()
                    .resolve_checked(mesh, channel.type_id, &channel.parameter)
                    .map_err(io::Error::other)?
            } else {
                None
            };
            let value = if let Some(owner) = owner {
                let binding = crate::animation_texture_modifier::TextureModifierEntryBinding {
                    track: entry.track,
                    channel: entry.channel,
                    axis: channel.axis,
                    owner,
                };
                state
                    .stamp(&binding, channel.type_id)
                    .map_err(io::Error::other)?
            } else {
                0.0
            }; // An entry with a null target stamps zero.
            snapshot.set_capture_stamp(
                entry.track,
                entry.channel,
                super::CapturedEntryStamp::Scalar(value),
            )?;
        }
        Ok(())
    }
}
