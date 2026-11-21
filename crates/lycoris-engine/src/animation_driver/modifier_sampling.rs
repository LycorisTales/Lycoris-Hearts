//! Selected-model IDOM modifier state at controller bind, Run and switch.
use super::{ActorAnimation, ActorPose, AnimationDriver, PoseSnapshot};
use crate::{
    actors::{ActorId, ActorStore},
    animation_colour::ColourControllerTrack,
    animation_precreate::{
        RowAcquisition,
        modifiers::{
            ModifierEntryStamp, ModifierRuntimeState, PreparedNativeModifierRow,
            native_failed_row_cursor, native_retained_row_fails, prepare_native_modifier_row,
            prepare_retained_native_modifier_row,
        },
    },
    world::EventAssets,
};
use std::io;

impl AnimationDriver {
    pub(super) fn bind_normal_controller(
        actors: &mut ActorStore,
        id: ActorId,
        tracks: &[ColourControllerTrack],
        flags: Option<[u8; 2]>,
        sub: bool,
    ) -> io::Result<()> {
        let actor = actors
            .get(id)
            .ok_or_else(|| io::Error::other("controller actor absent"))?;
        let model = actor
            .animation
            .colours
            .as_ref()
            .ok_or_else(|| io::Error::other("controller selected model absent"))?;
        let layout = actor.animation.modifiers.layout();
        let installed = actor.animation.modifiers.installed();
        let texture_layout = actor.animation.texture_modifiers.layout().clone();
        let texture_installed = actor.animation.texture_modifiers.installed();
        let collision_layout = actor.animation.collision_fields.layout().clone();
        if native_failed_row_cursor(model, tracks, sub).is_some() {
            return Err(io::Error::other(
                "normal controller native constructor has no allocation arm",
            ));
        }
        let row = prepare_native_modifier_row(
            model,
            tracks,
            &layout,
            &texture_layout,
            &collision_layout,
            sub,
        )
        .map_err(io::Error::other)?;
        let needs = |check: fn(&crate::animation_colour::ControllerChannel) -> bool| {
            row.controller.entries.iter().any(|entry| {
                entry.interface != crate::animation_colour::ControllerInterface::Absent
                    && check(&tracks[entry.track].channels[entry.channel])
            })
        };
        if !installed
            && needs(|channel| {
                channel.parameter_kind == 2 && matches!(channel.type_id, 62..=64 | 68..=75)
            })
        {
            return Err(io::Error::other(
                "normal controller lacks selected-model IDOM metadata",
            ));
        }
        if !texture_installed
            && needs(|channel| {
                channel.parameter_kind == 2
                    && matches!(channel.type_id, 30..=36 | 65..=67 | 76..=78)
            })
        {
            return Err(io::Error::other(
                "normal controller lacks selected-model SPF texture metadata",
            ));
        }
        if !actor.animation.collision_fields.installed()
            && needs(|channel| {
                channel.parameter_kind != 2 && matches!(channel.selector, 0xf0..=0xf3)
            })
        {
            return Err(io::Error::other(
                "normal controller lacks selected-model RTA collision metadata",
            ));
        }
        let actor = actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("controller actor absent"))?;
        let colours = actor
            .animation
            .colours
            .as_mut()
            .ok_or_else(|| io::Error::other("controller selected model absent"))?;
        let controller = &row.controller;
        colours.name_cursor = controller.final_cursor;
        if sub {
            colours.sub_tracks = Some(controller.tracks.clone());
            colours.sub_entries = Some(controller.entries.clone());
            colours.sub_targets = Some(controller.targets.clone());
            colours.sub_flags = flags;
        } else {
            colours.main_tracks = Some(controller.tracks.clone());
            colours.main_entries = Some(controller.entries.clone());
            colours.main_targets = Some(controller.targets.clone());
            colours.main_flags = flags;
        }
        actor.animation.modifiers.bind(&row, sub)?;
        actor
            .animation
            .texture_modifiers
            .bind_current(colours, sub)
            .map_err(io::Error::other)?;
        actor
            .animation
            .collision_fields
            .bind_current(colours, sub)
            .map_err(io::Error::other)?;
        Ok(())
    }

    /// Install one immutable model's IDOM records and initial live values.
    /// Call beside prepare_colour_model, once per model allocation.
    pub(super) fn prepare_modifier_model(
        actors: &mut ActorStore,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get(id) else {
            return Ok(());
        };
        let Some(file) = actor.file else {
            return Ok(());
        };
        let Some(layout) =
            assets.actor_precreated_modifier_layout(file.disk, actor.modelling_selector)?
        else {
            return Ok(());
        };
        let state = ModifierRuntimeState::from_layout(&layout)?;
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.modifiers = state;
        }
        Ok(())
    }

    pub(super) fn bind_modifier_controller(
        animation: &mut ActorAnimation,
        sub: bool,
    ) -> io::Result<()> {
        let Some(colours) = animation.colours.as_ref() else {
            return Ok(());
        };
        animation
            .modifiers
            .bind_current(colours, sub)
            .map_err(io::Error::other)
    }

    /// SAF sidecar entries are already in native control-list order. Root-only
    /// publication produces only root entries, so no modifier is written there.
    pub(super) fn apply_modifier_sample(
        state: &mut ModifierRuntimeState,
        pose: &ActorPose,
        sub: bool,
    ) -> io::Result<()> {
        for write in pose.modifier_writes() {
            if !matches!(write.type_id, 62..=64 | 68..=75) {
                continue;
            }
            state.apply_write(*write, sub).map_err(io::Error::other)?;
        }
        Ok(())
    }

    pub(super) fn freeze_modifier_stamps(
        state: &ModifierRuntimeState,
        colours: &crate::animation_colour::ModelColourState,
        snapshot: &mut PoseSnapshot,
        sub: bool,
    ) -> io::Result<()> {
        let tracks = if sub {
            colours.sub_tracks.as_ref()
        } else {
            colours.main_tracks.as_ref()
        };
        let Some(tracks) = tracks else {
            return Ok(());
        };
        let entries = if sub {
            colours.sub_entries.as_ref()
        } else {
            colours.main_entries.as_ref()
        };
        if let Some(entries) = entries {
            for entry in entries {
                let channel = tracks
                    .get(entry.track)
                    .and_then(|track| track.channels.get(entry.channel))
                    .ok_or_else(|| io::Error::other("modifier capture channel outside tracks"))?;
                if entry.interface != crate::animation_colour::ControllerInterface::Present
                    || state
                        .binding_for_entry(entry.track, entry.channel, sub)
                        .is_some()
                {
                    continue;
                }
                match channel.type_id {
                    68..=72 => snapshot.skip_capture_entry(entry.track, entry.channel)?,

                    62..=64 => snapshot.set_capture_stamp(
                        entry.track,
                        entry.channel,
                        super::CapturedEntryStamp::Scalar(0.0),
                    )?,
                    _ => {}
                }
            }
        }
        for binding in state.bindings(sub) {
            let channel = tracks
                .get(binding.track)
                .and_then(|track| track.channels.get(binding.channel))
                .ok_or_else(|| io::Error::other("modifier capture channel outside tracks"))?;
            let stamp = state
                .stamp_for_entry(binding, channel.type_id, channel.axis)
                .map_err(io::Error::other)?;
            let stamp = match stamp {
                ModifierEntryStamp::Scalar(value) => super::CapturedEntryStamp::Scalar(value),
                ModifierEntryStamp::Vector(value) => super::CapturedEntryStamp::Vector(value),
            };
            snapshot.set_capture_stamp(binding.track, binding.channel, stamp)?;
        }
        Ok(())
    }
}

impl AnimationDriver {
    /// GetSafController: mode1 rebuilds on each access; mode2 returns its
    /// previously allocated row or retries a bare one. Source and bindings
    /// remain owned by the slot and are checkpointed with it.
    pub(super) fn acquire_cached_main(
        actors: &mut ActorStore,
        assets: &mut dyn EventAssets,
        id: ActorId,
        address: super::ClipAddress,
    ) -> io::Result<Option<RowAcquisition>> {
        Self::acquire_cached_row(actors, assets, id, address, false)
    }
    pub(super) fn acquire_cached_sub(
        actors: &mut ActorStore,
        assets: &mut dyn EventAssets,
        id: ActorId,
        address: super::ClipAddress,
    ) -> io::Result<Option<RowAcquisition>> {
        Self::acquire_cached_row(actors, assets, id, address, true)
    }
    fn acquire_cached_row(
        actors: &mut ActorStore,
        assets: &mut dyn EventAssets,
        id: ActorId,
        address: super::ClipAddress,
        sub: bool,
    ) -> io::Result<Option<RowAcquisition>> {
        let Some(actor) = actors.get(id) else {
            return Ok(None);
        };
        if actor
            .animation
            .precreated_sources
            .get(usize::from(address.slot))
            .and_then(Option::as_ref)
            .is_none()
        {
            return Ok(None);
        }
        let model = actor
            .animation
            .colours
            .clone()
            .ok_or_else(|| io::Error::other("cached controller has no selected model owner"))?;
        let layout = actor.animation.modifiers.layout();
        let installed = actor.animation.modifiers.installed();
        let texture_layout = actor.animation.texture_modifiers.layout().clone();
        let texture_installed = actor.animation.texture_modifiers.installed();
        let collision_present = actor.animation.collision_fields.installed();
        let collision_layout = actor.animation.collision_fields.layout().clone();
        let mut table = actor.animation.precreated_sources[usize::from(address.slot)]
            .as_ref()
            .unwrap()
            .clone();
        let mut binding_model = model;
        let kept = table
            .row_bound_targets(address.index as usize)
            .map(<[Option<usize>]>::to_vec);
        let result =
            table.acquire_native(address.index as usize, |_index, _offset, retained| {
                let Some(tracks) =
                    assets.retained_animation_binding_tracks(address, retained.clone())?
                else {
                    return Ok(None);
                };
                let Some(flags) =
                    assets.retained_animation_controller_flags(address, retained.clone())?
                else {
                    return Ok(None);
                };
                let row = if let Some(kept) = kept.as_deref() {
                    // A row created before keeps its bound nodes; nothing is
                    // searched again.
                    if native_retained_row_fails(&binding_model, &tracks, kept, sub) {
                        return Ok(None);
                    }
                    prepare_retained_native_modifier_row(
                        &binding_model,
                        &tracks,
                        kept,
                        &layout,
                        &texture_layout,
                        &collision_layout,
                        sub,
                    )
                } else {
                    if let Some(cursor) = native_failed_row_cursor(&binding_model, &tracks, sub) {
                        binding_model.name_cursor = cursor;
                        return Ok(None);
                    }
                    prepare_native_modifier_row(
                        &binding_model,
                        &tracks,
                        &layout,
                        &texture_layout,
                        &collision_layout,
                        sub,
                    )
                }
                .map_err(io::Error::other)?;
                if !installed
                    && row.controller.entries.iter().any(|entry| {
                        let channel = &tracks[entry.track].channels[entry.channel];
                        entry.interface != crate::animation_colour::ControllerInterface::Absent
                            && channel.parameter_kind == 2
                            && matches!(channel.type_id, 62..=64 | 68..=75)
                    })
                {
                    return Err(io::Error::other(
                        "cached controller lacks selected-model IDOM metadata",
                    ));
                }
                if !texture_installed
                    && row.controller.entries.iter().any(|entry| {
                        let channel = &tracks[entry.track].channels[entry.channel];
                        entry.interface != crate::animation_colour::ControllerInterface::Absent
                            && channel.parameter_kind == 2
                            && matches!(channel.type_id, 30..=36 | 65..=67 | 76..=78)
                    })
                {
                    return Err(io::Error::other(
                        "cached controller lacks selected-model SPF texture metadata",
                    ));
                }
                if !collision_present
                    && row.controller.entries.iter().any(|entry| {
                        let channel = &tracks[entry.track].channels[entry.channel];
                        entry.interface != crate::animation_colour::ControllerInterface::Absent
                            && channel.parameter_kind != 2
                            && matches!(channel.selector, 0xf0..=0xf3)
                    })
                {
                    return Err(io::Error::other(
                        "cached controller lacks selected-model RTA collision metadata",
                    ));
                }
                binding_model.name_cursor = row.controller.final_cursor;
                Ok(Some((row, flags)))
            })?;
        if matches!(
            result,
            RowAcquisition::Constructed | RowAcquisition::Missing
        ) {
            if let Some(actor) = actors.get_mut(id) {
                if let Some(colours) = actor.animation.colours.as_mut() {
                    colours.name_cursor = binding_model.name_cursor;
                }
            }
        }
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.precreated_sources[usize::from(address.slot)] = Some(table);
        }
        Ok(Some(result))
    }

    pub(super) fn install_cached_sub_bindings(
        animation: &mut ActorAnimation,
        address: super::ClipAddress,
    ) -> io::Result<bool> {
        let Some(table) = animation
            .precreated_sources
            .get(usize::from(address.slot))
            .and_then(Option::as_ref)
        else {
            return Ok(false);
        };
        let Some(mut controller) = table.row_plan(address.index as usize).cloned() else {
            return Ok(false);
        };

        for entry in &mut controller.entries {
            if entry.target == crate::animation_colour::ControllerTarget::Differential {
                entry.target = controller
                    .targets
                    .get(entry.track)
                    .copied()
                    .flatten()
                    .map_or(
                        crate::animation_colour::ControllerTarget::Absent,
                        crate::animation_colour::ControllerTarget::Node,
                    );
            }
        }
        let flags = table.row_flags(address.index as usize);
        let modifiers = table
            .row_modifiers(address.index as usize)
            .unwrap_or(&[])
            .to_vec();
        let Some(colours) = animation.colours.as_mut() else {
            return Ok(false);
        };
        colours.sub_tracks = Some(controller.tracks.clone());
        colours.sub_entries = Some(controller.entries.clone());
        colours.sub_targets = Some(controller.targets.clone());
        colours.sub_flags = flags;
        animation.modifiers.bind(
            &PreparedNativeModifierRow {
                controller,
                modifiers,
            },
            true,
        )?;
        animation
            .texture_modifiers
            .bind_current(colours, true)
            .map_err(io::Error::other)?;
        animation
            .collision_fields
            .bind_current(colours, true)
            .map_err(io::Error::other)?;
        Ok(true)
    }

    pub(crate) fn clear_cached_main_bindings(animation: &mut ActorAnimation) -> io::Result<()> {
        let Some(colours) = animation.colours.as_mut() else {
            return Ok(());
        };
        colours.main_tracks = None;
        colours.main_entries = None;
        colours.main_targets = None;
        colours.main_flags = None;
        animation.modifiers.clear_bindings(false);
        animation
            .texture_modifiers
            .bind_current(colours, false)
            .map_err(io::Error::other)?;
        animation
            .collision_fields
            .bind_current(colours, false)
            .map_err(io::Error::other)?;
        Ok(())
    }

    pub(crate) fn install_cached_main_bindings(
        animation: &mut ActorAnimation,
        address: super::ClipAddress,
    ) -> io::Result<bool> {
        let Some(table) = animation
            .precreated_sources
            .get(usize::from(address.slot))
            .and_then(Option::as_ref)
        else {
            return Ok(false);
        };
        let Some(controller) = table.row_plan(address.index as usize).cloned() else {
            return Ok(false);
        };
        let flags = table.row_flags(address.index as usize);
        let modifiers = table
            .row_modifiers(address.index as usize)
            .unwrap_or(&[])
            .to_vec();
        let Some(colours) = animation.colours.as_mut() else {
            return Ok(false);
        };
        colours.main_tracks = Some(controller.tracks.clone());
        colours.main_entries = Some(controller.entries.clone());
        colours.main_targets = Some(controller.targets.clone());
        colours.main_flags = flags;
        animation.modifiers.bind(
            &PreparedNativeModifierRow {
                controller,
                modifiers,
            },
            false,
        )?;
        animation
            .texture_modifiers
            .bind_current(colours, false)
            .map_err(io::Error::other)?;
        animation
            .collision_fields
            .bind_current(colours, false)
            .map_err(io::Error::other)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/animation_driver/modifier_sampling/tests.rs"]
mod tests;
