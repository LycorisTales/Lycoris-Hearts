//! The battle loader plugin's equipment reload and its independent task.
use super::*;

impl World {
    pub(in crate::world) fn battle_loader_resources_ready(&self, id: ActorId) -> bool {
        let Some(actor) = self.actors.get(id) else {
            return false;
        };
        // The loading check includes children carrying this person's packed
        // owner identity. Equipment reads cannot be skipped at Exit2.
        let pending = |entry: &crate::actors::Actor| {
            entry.model_load != crate::actors::ModelLoadState::Idle
                || entry
                    .shared_model_load
                    .is_some_and(|bits| bits & 0x3ff != 0)
                || self
                    .action_bindings
                    .get(&entry.id)
                    .is_some_and(|binding| binding.pending)
        };
        if pending(actor) {
            return false;
        }
        let owner = (actor.number << 8) | (actor.packed & 255);
        !(actor.number < 305
            && self.actors.iter().any(|related| {
                related.packed & 0x0fff_ff00 == owner & 0x0fff_ff00 && pending(related)
            }))
    }

    fn battle_loader_weapon_class(&self, id: ActorId) -> io::Result<u8> {
        let number = self
            .actors
            .get(id)
            .ok_or_else(|| absent("loader equipment actor absent"))?
            .number;
        if number >= 305 {
            return Ok(0);
        }
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(0);
        };
        let Some(person) = seed.state.people.get(number) else {
            return Ok(0);
        };
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )?;
        // Equipped items come straight from the personal data, independently
        // of the selected parameter plugin and its not-yet-refreshed status.
        for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
            let item = items.record(u32::from(entry.item()))?;
            if item.kind() == 1 {
                return Ok(
                    ((u16::from_le_bytes([item.bytes()[0x18], item.bytes()[0x19]]) >> 7) & 15)
                        as u8,
                );
            }
        }
        Ok(0)
    }

    pub(super) fn battle_loader_model_selection(
        &self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<u8> {
        let order = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle loader actor absent"))?
            .order;
        let character = u16::try_from(order.character)
            .map_err(|_| absent("battle loader character exceeds native u16"))?;
        let mut model = order.placement_c;
        if model == 0 {
            model = self
                .session_seed
                .as_ref()
                .and_then(|seed| seed.state.people.get(order.character))
                .map_or(1, |person| person.armor_model());
            let next = model.wrapping_add(1);
            if assets
                .character_file_span(character, 0, u16::from(next))?
                .is_some()
            {
                model = next;
            }
        }
        Ok(model)
    }

    pub(super) fn battle_loader_animation_selection(
        &self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        model: u8,
    ) -> io::Result<(u8, [u16; 2])> {
        let order = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle loader actor absent"))?
            .order;
        let character = u16::try_from(order.character)
            .map_err(|_| absent("battle loader character exceeds native u16"))?;
        let odd = if model & 1 != 0 {
            model
        } else {
            model.wrapping_sub(1)
        };
        let weapon_class = self.battle_loader_weapon_class(id)?;
        let mut selected = [0u16; 3];
        if character == 1 {
            let list = if odd == 3 { 5 } else { u16::from(weapon_class) };
            if assets.character_file_span(character, 3, list)?.is_some() {
                selected[0] = list;
            }
        } else {
            for (base, selection) in selected.iter_mut().enumerate() {
                for list in 1..=u16::MAX {
                    if assets.character_file_span(character, 3, list)?.is_none() {
                        break;
                    }
                    let Some(alias) = assets.prepared_character_file_alias(character, 3, list)?
                    else {
                        break;
                    };
                    let alias_model = ((alias >> 6) & 63) as u8;
                    if alias & 63 != base as u16 + 10 * u16::from(order.flags.model_variant())
                        || ![model, odd].contains(&alias_model)
                    {
                        continue;
                    }
                    let style = (alias >> 12) as u8;
                    if style == weapon_class {
                        *selection = list;
                        break;
                    }
                    if style == 0 {
                        *selection = list;
                    }
                }
            }
        }
        if selected[1] == 0 {
            selected[1] = selected[2];
        }
        let animation_type = match (selected[0] != 0, selected[1] != 0) {
            (false, true) => {
                selected[0] = selected[1];
                selected[1] = 0;
                3
            }
            (true, false) => 2,
            (true, true) => {
                if order.flags.flying() {
                    selected.swap(0, 1);
                    5
                } else {
                    4
                }
            }
            (false, false) => {
                if assets
                    .character_file_span(character, 1, u16::from(odd))?
                    .is_some()
                {
                    1
                } else {
                    0
                }
            }
        };
        Ok((animation_type, [selected[0], selected[1]]))
    }

    /// The load start's dry-run bits: model=1, animation=2. Empty selections
    /// are skipped; they do not remove an existing alternate slot.
    pub(super) fn battle_loader_selection_changed(
        &self,
        id: ActorId,
        model: u8,
        animation_type: u8,
        selected: [u16; 2],
    ) -> io::Result<u8> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("battle loader selection actor absent"))?;
        let mut changed = u8::from(actor.modelling_selector != Some(model));
        if animation_type == 1 {
            // A dry run skips only the load. Both paths always set changed
            // bit 2 for a found field-animation fallback, even when its
            // selector is unchanged.
            changed |= 2;
        } else {
            for (slot, list) in selected.into_iter().enumerate() {
                if list != 0
                    && actor.animation_slot(slot as u8).unwrap_or(0) != (u32::from(list) | 0xc00)
                {
                    changed |= 2;
                }
            }
        }
        Ok(changed)
    }

    /// The load start's three equipment displays use direct display mode 1.
    /// A nonpositive kind is unfiltered.
    pub(super) fn battle_loader_display_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        let number = self
            .actors
            .get(id)
            .ok_or_else(|| absent("battle equipment display actor absent"))?
            .number;
        if number >= 305 {
            return Ok(());
        }
        let Some(person) = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(number))
        else {
            return Ok(());
        };
        let items = person
            .inventory
            .entries()
            .filter(|entry| entry.equipped())
            .map(crate::inventory::ItemInfo::item)
            .collect::<Vec<_>>();
        for kind in [1, 0, 3] {
            self.display_equipment_owned_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                &items,
                kind,
                1,
            )?;
        }
        Ok(())
    }

    pub(crate) fn battle_reload_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<bool> {
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[1] != 0x201)
        {
            return Ok(false); // LoaderBase::Reload returns0.
        }
        let model = self.battle_loader_model_selection(assets, id)?;
        let (animation_type, selected) =
            self.battle_loader_animation_selection(assets, id, model)?;
        let changed = self.battle_loader_selection_changed(id, model, animation_type, selected)?;
        let plugin = self.battle.plugins.get_mut(&id).unwrap();
        plugin.loader_reload_pending = true;
        plugin.loader_started = false;
        plugin.loader_status = 0xff;

        // Reload detaches model+linked animation only (0x201), then
        // animation slot 0 (4). Action 20 and other slots survive.
        if changed & 1 != 0 {
            self.detach_animation_data_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                0x80,
                true,
            )?;
            self.detach_shared_actor_model_resource(id);
            if self.detach_actor_model_with_scripts(assets, interpreter.as_deref_mut(), id)? {
                self.actors
                    .get_mut(id)
                    .ok_or_else(|| absent("equipment actor retired during model detach"))?
                    .modelling_selector = None;
            }
            self.equipment_character_detached_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                0x201,
            )?;
        }
        if changed & 2 != 0 {
            self.detach_animation_data_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                1,
                false,
            )?;
            self.equipment_character_detached_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                4,
            )?;
        }
        self.battle_update_attach_status(id)?;
        Ok(changed & 3 != 0)
    }

    /// The reload task advances only its loader while the character's run is
    /// halted by camp. It never replays attach 2's stand placement or ailments.
    pub(crate) fn battle_run_equipment_reload_tasks(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        let pending = self
            .battle
            .plugins
            .iter()
            .filter(|(_, plugin)| plugin.loader_reload_pending)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in pending {
            if self.actors.get(id).is_none() || self.battle.plugins[&id].loader_status == 4 {
                self.battle
                    .plugins
                    .get_mut(&id)
                    .unwrap()
                    .loader_reload_pending = false;
                continue;
            }
            // Each process call takes one status arm; a read finishing in
            // status 1 becomes 2 now and attaches on the following task run.
            let attach_pending = self.battle.plugins[&id].loader_status == 2;
            self.battle_loader_run(assets, interpreter.as_deref_mut(), id)?;
            if attach_pending && self.battle.plugins[&id].loader_status == 2 {
                if !self.actors.get(id).is_some_and(|actor| actor.data_attached)
                    && !self.attach_actor_model_handler_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        false,
                    )?
                {
                    return Err(absent("battle reload model attachment refused"));
                }
                self.battle_loader_check_animation_precreate(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                )?;
                self.battle_refresh_action_catalog(id)?;
                let animation_type = self.battle.plugins[&id].loader_animation_type;
                self.battle
                    .character_mut(id)
                    .ok_or_else(|| absent("battle reload character retired during attach"))?
                    .action
                    .animation_type = animation_type;
                self.battle.plugins.get_mut(&id).unwrap().loader_status = 3;
                self.battle_update_attach_status(id)?;
            }
        }
        Ok(())
    }

    /// Keeps the active motion slot's controllers precreated and releases the
    /// loader's other slot. A slot whose clip is playing, or about to play, is
    /// left alone.
    pub(in crate::world) fn battle_loader_check_animation_precreate(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[1] != 0x201)
        {
            return Ok(());
        }
        let Some(active) = self
            .actors
            .get(id)
            .map(|actor| actor.animation.motion_active_slot)
        else {
            return Ok(());
        };
        for slot in 0..2u8 {
            let Some(actor) = self.actors.get(id) else {
                return Ok(());
            };
            let running = actor.anim.running();
            let busy = running.is_some_and(|block| block.index & 0x00ff_ffff != 0)
                || actor.anim.next_parked().is_some();
            if busy && running.map_or(0, |block| block.slot) == slot {
                continue;
            }
            let mode = u8::from(slot == active);
            if actor.animation.precreated_mode(slot).unwrap_or(0) == mode {
                continue;
            }
            self.precreate_animation_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                slot,
                mode | 0x80,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_equipment_reload.rs"]
mod tests;
