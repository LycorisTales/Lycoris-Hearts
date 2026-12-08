//! Native slot mode2 construction from the stored FAS and the selected models.
use super::{EventAssets, World};
use crate::animation_precreate::collision::CollisionControllerLayout;
use crate::animation_texture_modifier::TextureModifierLayout;
use crate::{
    actors::ActorId,
    animation_driver::{AnimationDriver, ClipAddress},
    animation_precreate::{
        PrecreatedSourceTable,
        modifiers::{
            ModifierModelLayout, PreparedNativeModifierRow, native_failed_row_reached_prefix,
            native_retained_row_fails, prepare_native_modifier_row,
            prepare_retained_native_modifier_row,
        },
    },
};
use std::io;

fn missing_reached_metadata(
    row: &PreparedNativeModifierRow,
    modifier_present: bool,
    texture_present: bool,
    collision_present: bool,
) -> Option<&'static str> {
    for entry in &row.controller.entries {
        if entry.interface == crate::animation_colour::ControllerInterface::Absent {
            continue;
        }
        let channel = &row.controller.tracks[entry.track].channels[entry.channel];
        if !modifier_present
            && channel.parameter_kind == 2
            && matches!(channel.type_id, 62..=64 | 68..=75)
        {
            return Some("IDOM");
        }
        if !texture_present
            && channel.parameter_kind == 2
            && matches!(channel.type_id, 30..=36 | 65..=67 | 76..=78)
        {
            return Some("SPF texture");
        }
        if !collision_present
            && channel.parameter_kind != 2
            && matches!(channel.selector, 0xf0..=0xf3)
        {
            return Some("RTA collision");
        }
    }
    None
}

impl World {
    pub(super) fn construct_precreated_mode2(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        slot: u8,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(false);
        };
        let Some(file) = actor.file else {
            return Ok(false);
        };
        let Some(set) = actor.animation_slot(slot) else {
            return Ok(false);
        };
        let source = actor.animation.precreated_sources[usize::from(slot)]
            .as_ref()
            .map(|table| table.source().clone())
            .or_else(|| actor.animation.loaded_sources[usize::from(slot)].clone());
        let Some(source) = source else {
            return Ok(false);
        };
        if !actor.anim.data_attached() {
            return Ok(false);
        }
        AnimationDriver::prepare_colour_model(&mut self.actors, assets, id)?;
        let Some(model) = self
            .actors
            .get(id)
            .and_then(|actor| actor.animation.colours.clone())
        else {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                format!(
                    "actor slot {} has no selected model controller owner for cached slot {slot}",
                    id.index
                ),
                self.tick,
            )
            .into_error());
        };
        let modifier_layout = assets.actor_precreated_modifier_layout(
            file.disk,
            self.actors
                .get(id)
                .and_then(|actor| actor.modelling_selector),
        )?;
        let metadata_present = modifier_layout.is_some();
        let layout =
            modifier_layout.map_or_else(ModifierModelLayout::default, |layout| (*layout).clone());
        let texture_layout = assets.actor_texture_modifier_layout(
            file.disk,
            self.actors
                .get(id)
                .and_then(|actor| actor.modelling_selector),
        )?;
        let texture_present = texture_layout.is_some();
        let texture_layout =
            texture_layout.map_or_else(TextureModifierLayout::default, |layout| (*layout).clone());
        let collision_layout = assets.actor_precreated_collision_layout(
            file.disk,
            self.actors
                .get(id)
                .and_then(|actor| actor.modelling_selector),
        )?;
        let collision_present = collision_layout.is_some();
        let collision_layout = collision_layout
            .map_or_else(CollisionControllerLayout::default, |layout| {
                (*layout).clone()
            });
        let had_table = self
            .actors
            .get(id)
            .is_some_and(|actor| actor.animation.precreated_sources[usize::from(slot)].is_some());
        let mut table = self
            .actors
            .get(id)
            .and_then(|actor| actor.animation.precreated_sources[usize::from(slot)].clone())
            .map_or_else(|| PrecreatedSourceTable::new(source.clone()), Ok)?;
        let mut binding_model = model;
        let kept: Vec<Option<Vec<Option<usize>>>> = (0..table.rows().len())
            .map(|index| {
                table
                    .row_bound_targets(index)
                    .map(<[Option<usize>]>::to_vec)
            })
            .collect();
        table.prepare_mode2_native(|index, _offset, retained| {
            let address = ClipAddress { disk: file.disk, set, index: index as u32, slot };
            let Some(tracks) = assets.retained_animation_binding_tracks(address, retained.clone())? else {
                return Ok(None);
            };
            let Some(flags) = assets.retained_animation_controller_flags(address, retained.clone())? else {
                return Ok(None);
            };
            if let Some(kept) = kept.get(index).and_then(Option::as_deref) {
                // A row created before keeps its bound nodes; nothing is
                // searched again.
                if native_retained_row_fails(&binding_model, &tracks, kept, false) {
                    return Ok(None);
                }
                let row = prepare_retained_native_modifier_row(&binding_model, &tracks, kept,
                    &layout, &texture_layout, &collision_layout, false)
                    .map_err(|reason| crate::accuracy::UnsupportedBehavior::new("AM05",
                        format!("actor slot {} cached slot {slot} row {index} create controllers: {reason}", id.index), self.tick).into_error())?;
                if let Some(kind) = missing_reached_metadata(&row,
                    metadata_present, texture_present, collision_present) {
                    return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                        format!("actor slot {} cached slot {slot} row {index} lacks selected-model {kind} metadata", id.index),
                        self.tick).into_error());
                }
                return Ok(Some((row, flags)));
            }
            if let Some((cursor, reached)) =
                native_failed_row_reached_prefix(&binding_model, &tracks, false) {
                if !reached.is_empty() {
                    let prefix = prepare_native_modifier_row(&binding_model, &reached,
                        &layout, &texture_layout, &collision_layout, false)
                        .map_err(|reason| crate::accuracy::UnsupportedBehavior::new("AM05",
                            format!("actor slot {} cached slot {slot} row {index} reached prefix: {reason}", id.index),
                            self.tick).into_error())?;
                    if let Some(kind) = missing_reached_metadata(&prefix,
                        metadata_present, texture_present, collision_present) {
                        return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                            format!("actor slot {} cached slot {slot} row {index} lacks selected-model {kind} metadata", id.index),
                            self.tick).into_error());
                    }
                }
                binding_model.name_cursor = cursor;
                return Ok(None);
            }
            let row = prepare_native_modifier_row(&binding_model, &tracks, &layout,
                &texture_layout, &collision_layout, false)
                .map_err(|reason| crate::accuracy::UnsupportedBehavior::new("AM05",
                    format!("actor slot {} cached slot {slot} row {index} create controllers: {reason}", id.index), self.tick).into_error())?;
            if let Some(kind) = missing_reached_metadata(&row,
                metadata_present, texture_present, collision_present) {
                return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                    format!("actor slot {} cached slot {slot} row {index} lacks selected-model {kind} metadata", id.index),
                    self.tick).into_error());
            }
            binding_model.name_cursor = row.controller.final_cursor;
            Ok(Some((row, flags)))
        })?;
        if let Some(actor) = self.actors.get_mut(id) {
            if let Some(colours) = actor.animation.colours.as_mut() {
                colours.name_cursor = binding_model.name_cursor;
            }
            actor.animation.precreated_sources[usize::from(slot)] = Some(table);

            if had_table
                && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                && let Some(block) = actor.anim.running().filter(|block| block.slot == slot)
            {
                let address = ClipAddress {
                    disk: file.disk,
                    set,
                    index: block.index,
                    slot,
                };
                if !AnimationDriver::install_cached_main_bindings(&mut actor.animation, address)? {
                    return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                        format!("callback-active Main row {} was deleted during cached mode2 construction", block.index),
                        self.tick).into_error());
                }
            }
        }
        Ok(true)
    }

    /// Bit 0x80 on a fresh mode 1 table pre-binds its rows against the
    /// attached model, moving the model's name cursor as the lookups go.
    pub(super) fn prebind_precreated_rows(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        slot: u8,
    ) -> io::Result<()> {
        AnimationDriver::prepare_colour_model(&mut self.actors, assets, id)?;
        let Some(actor) = self.actors.get_mut(id) else {
            return Ok(());
        };
        let animation = &mut actor.animation;
        let (Some(model), Some(table)) = (
            animation.colours.as_mut(),
            animation.precreated_sources[usize::from(slot)].as_mut(),
        ) else {
            return Ok(());
        };
        table.prebind(|name, hash| model.search_node(name, hash));
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/precreation_runtime/tests.rs"]
mod tests;
