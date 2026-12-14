//! Action selector and load-check bindings, separate from shared file nodes.
use super::*;
use crate::character_files::{CharacterFileKey, LoadResult};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActionBinding {
    pub key: CharacterFileKey,
    pub pending: bool,
}

impl World {
    /// Global character scripts stop before movement/main retirement,
    /// independently of the animation-slot detach mask.
    pub(super) fn stop_character_for_detach_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        if actor.clone_of.is_some() {
            return Ok(());
        }
        let character = actor.number as u16;
        let variant = (actor.packed & 255) as u16;
        let interpreter = interpreter.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "character script detach requires the global-script interpreter",
            )
        })?;
        interpreter.stop_character_scripts(
            &mut WorldHost {
                world: self,
                assets,
            },
            character,
            variant,
        )?;
        if self.actors.get(id).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "current character deleted or replaced during global script detach cleanup",
            ));
        }
        // Stopping scripts may replace the player; matching follows it.
        self.vibration
            .stop_character_descriptor(character, variant)?;

        let talk_identity = (u32::from(variant) << 16) | u32::from(character);
        if self.talk_resources.slot(0).is_some_and(|slot| {
            matches!(slot.source, super::talk_resources::SlotSource::Attached { identity }
                if identity == talk_identity)
        }) {
            let released = self.talk_resources.release(0);
            if released.closed_window {
                self.release_talk_window(assets);
            }
        }

        let input = self.move_tick_input(id);
        let outcome = self
            .actors
            .get_mut(id)
            .unwrap()
            .movement
            .move_pause(2, &input);
        self.drain_move_pause(assets, id, outcome)?;
        crate::animation_script::stop_current(self, assets, interpreter, id)?;
        if self.actors.get(id).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "current character deleted or replaced during StopCharacter cleanup",
            ));
        }
        Ok(())
    }

    pub(super) fn admit_character_file(
        &mut self,
        assets: &mut dyn EventAssets,
        key: CharacterFileKey,
        count: u32,
    ) -> io::Result<LoadResult> {
        // Existing nodes are reused before the metadata lookup.
        let (span, packed) = if self.character_files.contains(key) {
            (None, None)
        } else {
            let span = assets.character_file_span(key.character, key.kind, key.list)?;
            let packed = if span.is_some() {
                self.packing_files
                    .character_member(key.character, key.kind, key.list as u8)?
            } else {
                None
            };
            (span, packed)
        };
        let result = self.character_files.load_count(key, span, packed, count);
        if let Some(incarnation) = result.incarnation() {
            if let Some(bytes) = self
                .character_files
                .pending_file(key, incarnation)
                .and_then(|p| p.source.packed_bytes())
            {
                self.character_files
                    .complete_loaded(key, incarnation, bytes)?;
            }
        }
        Ok(result)
    }

    pub(super) fn load_actor_action(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        list: u16,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(false);
        };
        if actor.action.unwrap_or(0) == list {
            return Ok(true);
        }
        let character = actor.number as u16;
        self.detach_actor_action(id);
        if list == 0 {
            return Ok(true);
        }
        if !assets.character_file_source_owned() {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "WG13",
                    "character action-file source unavailable",
                    self.tick,
                )
                .into_error());
            }
            // Explicit Preview continuation for providers without file ownership.
            self.actors.get_mut(id).unwrap().action = Some(list);
            return Ok(true);
        }
        let key = CharacterFileKey::action(character, list);
        let Some(_) = self.admit_character_file(assets, key, 1)?.incarnation() else {
            return Ok(false);
        };
        self.actors.get_mut(id).unwrap().action = Some(list);
        self.action_bindings
            .insert(id, ActionBinding { key, pending: true });
        Ok(true)
    }

    pub(super) fn detach_actor_action(&mut self, id: ActorId) {
        if let Some(binding) = self.action_bindings.remove(&id) {
            // Detaching releases by the current character/list selector, even
            // if an earlier forced release replaced that node.
            if let Some(incarnation) = self.character_files.incarnation(binding.key) {
                self.character_files.release(binding.key, incarnation);
            }
        }
        if let Some(actor) = self.actors.get_mut(id) {
            actor.action = None;
        }
    }

    /// The model data detach; actor slots and animation links are not
    /// destroyed by this model-only step. Manager callbacks are separate.
    #[cfg(test)]
    pub(super) fn detach_actor_model(&mut self, id: ActorId) -> io::Result<bool> {
        self.detach_actor_model_with_scripts(&mut NoAssets, None, id)
    }

    pub(super) fn detach_actor_model_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<bool> {
        if self.actors.get(id).is_none() {
            return Ok(false);
        }
        // Validate the whole model/clone detach before callbacks or
        // attachment writes. A corrupt child's portable particle owner must
        // leave the master, Tail registry and retryable clone chain intact.
        for target in self.actors.clone_deletion_order(id) {
            if !self
                .actors
                .get(target)
                .is_some_and(|actor| actor.data_attached)
            {
                continue;
            }
            for (index, owner) in self.actor_particle_owners.iter().enumerate() {
                if owner.actor == target && !owner.emitters.is_empty() {
                    self.validate_particle_retirement(&owner.emitters, index)?;
                }
            }
            // Ground's destructor deletes its separately owned ripple. Its
            // particle owner must also validate before ordinary effect-group
            // callbacks can mutate the source model's retryable state.
            if let Some(instance) = self
                .actors
                .get(target)
                .and_then(|actor| actor.ground_water)
                .and_then(|water| water.instance)
                && let Some(effect) = self.actors.find(4014, u32::from(instance))
            {
                if effect == target {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ground water record owns its own character",
                    ));
                }
                for child in self.actors.clone_deletion_order(effect) {
                    for (index, owner) in self.actor_particle_owners.iter().enumerate() {
                        if owner.actor == child && !owner.emitters.is_empty() {
                            self.validate_particle_retirement(&owner.emitters, index)?;
                        }
                    }
                }
            }
        }
        // Preserve the source link until the portrait owner has retired its tree.
        if self.messages.bustup.live() != 0 {
            let roots = self
                .messages
                .bustup
                .slots()
                .map(|slot| slot.and_then(|p| p.clone));
            for root in roots.into_iter().flatten() {
                if root == id
                    || self
                        .actors
                        .get(root)
                        .is_some_and(|a| a.clone_of == Some(id))
                {
                    self.messages.bustup.unregister_clone(root);
                    self.delete_actor_with_scripts(assets, interpreter.as_deref_mut(), root, 1)?;
                    self.talk.snapshot.bustup = self.messages.bustup.publish();
                    if root == id {
                        return Ok(false);
                    }
                } else if self
                    .actors
                    .get(id)
                    .is_some_and(|actor| actor.clone_next.is_some())
                {
                    // A detached child loses both links before the next portrait update.
                    let copy = self
                        .actors
                        .descendants_native(root)
                        .into_iter()
                        .skip(1)
                        .find(|&copy| {
                            self.actors
                                .get(copy)
                                .is_some_and(|a| a.clone_of == Some(id))
                        });
                    if let Some(copy) = copy {
                        self.delete_actor_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            copy,
                            1,
                        )?;
                    }
                }
            }
        }
        self.release_tail_effects(id);
        self.release_ground_water_effect(assets, interpreter.as_deref_mut(), id)?;

        let mut detached = vec![id];
        detached.extend(
            self.actors
                .iter()
                .filter_map(|actor| match actor.attachment {
                    Some(crate::placement::Attachment::CharacterBone { parent, .. })
                        if parent == id =>
                    {
                        Some(actor.id)
                    }
                    _ => None,
                }),
        );
        for target in detached {
            let mut changed = false;
            if let Some(actor) = self.actors.get_mut(target)
                && actor.attachment.is_some()
            {
                let local = crate::placement::Placement {
                    position: actor.local_position(),
                    posture: actor.local_posture(),
                };
                actor.attachment = None;
                actor.attachment_serial = 0;
                actor.placement = local;
                actor.display_world = None;
                changed = true;
            }
            if changed {
                self.event_leave_parent_changed(target, false);
            }
        }
        let actor = self.actors.get(id).unwrap();
        if !actor.data_attached {
            return Ok(false);
        } // handler-null return
        let clone_source = actor.clone_of;
        if clone_source.is_none() {
            // The head is re-read each pass; a successful child detach pops it.
            for _ in 0..crate::actors::ACTOR_SLOTS {
                let Some(clone) = self.actors.get(id).and_then(|actor| actor.clone_next) else {
                    break;
                };
                if !self.detach_actor_model_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    clone,
                )? {
                    break;
                }
            }
        }
        self.retire_actor_particle_tree(id)?;
        // Keep a failed child's handler reachable from the master. Retrying
        // detach must revisit its owned tree rather than orphan it.
        if let Some(source) = clone_source {
            let next = self.actors.get(id).unwrap().clone_next;
            if let Some(origin) = self.actors.get_mut(source) {
                origin.clone_next = next;
                // A detach that leaves the source with no clone head sets its
                // modifier status 0.
                if next.is_none() {
                    origin.modifier_status = Some(0);
                }
            }
            let actor = self.actors.get_mut(id).unwrap();
            actor.clone_of = None;
            actor.clone_next = None;
        }
        let actor = self.actors.get_mut(id).unwrap();
        actor.detach_move_collision_option_classes()?;
        // The character's root object survives the handler with its draw flags.
        actor.retain_root_draw_flags();
        // The handler's meshes and engines go with it.
        actor.modifier_status = None;
        actor.engine_visibility.clear();
        actor.data_attached = false;
        // Detaching the character's data frees the clip-out record.
        actor.clip_out_list = None;
        actor.invalidate_model_facts();
        self.object_registration.retire_actor(id);
        self.faces.detach_model(id);
        Ok(true)
    }

    pub(crate) fn remove_actor(&mut self, id: ActorId) -> io::Result<bool> {
        self.remove_actor_with_scripts(&mut NoAssets, None, id)
    }

    /// The battle character manager's release forwards its event listeners
    /// before deleting the battle shell, keeping the field slot.
    pub(super) fn battle_character_released_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        self.release_tail_effects(id);
        self.release_ground_water_effect(assets, interpreter.as_deref_mut(), id)?;
        self.battle_visual_character_released(id);
        self.battle_delete_character(assets, interpreter, id, true)
    }

    /// Deleting a character tests bit 0 and repeatedly deletes the current
    /// first child class before deleting the character itself. Command 0x21's
    /// argument bit 7 owns this recursion; an unflagged model detach only
    /// releases the links.
    pub(crate) fn delete_actor_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        flags: u32,
    ) -> io::Result<bool> {
        if self.actors.get(id).is_none() {
            return Ok(false);
        }
        if flags & 1 != 0 {
            while let Some(child) = self.actors.children_native(id).first().copied() {
                self.delete_actor_with_scripts(assets, interpreter.as_deref_mut(), child, flags)?;
            }
        }
        self.remove_actor_with_scripts(assets, interpreter, id)
    }

    pub(crate) fn remove_actor_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<bool> {
        if self.actors.get(id).is_none() {
            return Ok(false);
        }

        for target in self.actors.clone_deletion_order(id) {
            // A release of the portrait root already owns its deletion.
            if self
                .messages
                .bustup
                .slots()
                .iter()
                .flatten()
                .any(|p| p.clone == Some(target))
            {
                self.messages.bustup.unregister_clone(target);
                while let Some(child) = self.actors.children_native(target).first().copied() {
                    self.delete_actor_with_scripts(assets, interpreter.as_deref_mut(), child, 1)?;
                }
                self.talk.snapshot.bustup = self.messages.bustup.publish();
            }
            self.stop_character_for_detach_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                target,
            )?;
            self.detach_animation_data_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                target,
                0xff,
                true,
            )?;
            self.detach_shared_actor_model_resource(target);
            self.detach_actor_model_with_scripts(assets, interpreter.as_deref_mut(), target)?;
            // The dedicated load-check detach callback precedes the other
            // submanager callbacks and has no character-clone guard.
            self.detach_actor_action(target);

            // The release is sent while the physical slot is still alive,
            // after the data detach and before the delete. The battle manager
            // retires its shell with keep_field=true. Its priority masks to
            // 0x800, before the equipment callback's 0x2800.
            self.battle_character_released_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                target,
            )?;
            self.equipment_character_released_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                target,
            )?;
            // Person class 0x11 (priority 0x80000000) follows equipment. Sub
            // managers are inserted after equal priorities, and the person
            // manager is added a step before class 2.
            self.person_character_released(assets, interpreter.as_deref_mut(), target)?;
            // Field class 2's unsigned priority 0x80000000 follows equipment.
            // It must read the identity before the physical delete.
            self.chara_put_character_released(target);
            self.faces.detach_model(target);
            if self.talk.participants.contains(&target) && self.talk.runtime.window_open() {
                // Speaker release lowers the bars even when the packet suppresses them.
                self.raise_obi(false);
                self.release_talk_window(assets);
                self.talk_resources.close_window();
            }
            self.actors.remove(target);
        }
        Ok(true)
    }

    /// The action load check, between the model and animation pending checks.
    pub(super) fn action_load_check_actor(&mut self, id: ActorId) -> io::Result<()> {
        let Some(binding) = self.action_bindings.get_mut(&id) else {
            return Ok(());
        };
        if !binding.pending {
            return Ok(());
        }
        let Some(incarnation) = self.character_files.incarnation(binding.key) else {
            binding.pending = false;
            return Ok(());
        };
        if self
            .character_files
            .pending_file(binding.key, incarnation)
            .is_some()
        {
            return Ok(());
        }
        self.character_files.develop(binding.key, incarnation)?;
        binding.pending = false;
        Ok(())
    }

    pub(super) fn action_files_loading(&self) -> bool {
        super::loading::characters_loading(self, 2)
            || self
                .character_files
                .pending()
                .any(|pending| pending.key.kind == crate::character_files::ACTION_KIND)
    }

    pub(super) fn resident_action_member(
        &mut self,
        id: ActorId,
        member: usize,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(binding) = self.action_bindings.get(&id) else {
            return Ok(None);
        };
        let key = binding.key;
        let Some(incarnation) = self.character_files.incarnation(key) else {
            return Ok(None);
        };
        self.character_files.develop(key, incarnation)?;
        Ok(self.character_files.ready_member(key, incarnation, member))
    }

    pub(crate) fn action_script_for_selection(
        &mut self,
        assets: &mut dyn EventAssets,
        character: u16,
        variant: u16,
        action: u16,
        member: u8,
        nested: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        if assets.character_file_source_owned() {
            match self.actors.find(u32::from(character), u32::from(variant)) {
                Some(id) => self.resident_action_script(id, member, nested),
                None => Ok(None),
            }
        } else {
            assets.person_act_script_for_action(character, variant, action, member, nested)
        }
    }

    pub(super) fn resident_action_script(
        &mut self,
        id: ActorId,
        member: u8,
        nested: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let Some(bytes) = self.resident_action_member(id, usize::from(member))? else {
            return Ok(None);
        };
        let bytes = if let Some(index) = nested {
            let kods = lycoris_formats::kods::Kods::parse(&bytes, 0)?;
            let Some(slice) = kods
                .internal_slices()?
                .into_iter()
                .find(|slice| slice.slot == index as usize)
            else {
                return Ok(None);
            };
            Arc::from(&bytes[slice.offset..slice.offset + slice.bytes])
        } else {
            bytes
        };
        Ok((bytes.get(..4) == Some(b"EVD\x01")).then_some(bytes))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/action_files/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/action_files/fall_lifetime_tests.rs"]
mod fall_lifetime_tests;
