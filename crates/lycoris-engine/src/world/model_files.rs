//! USA actor model admission282370, load-check2806C0 and manager release281300.
use super::*;
use crate::{
    actors::ModelLoadState,
    model_resources::{Key, SourceLocator},
};

impl World {
    /// CSsfHandler.CreateTree admission, not raw package preload/readiness.
    /// Retain the constructor input before late metadata preparation; callbacks
    /// observe the same already-created objects throughout this model lifetime.
    pub(super) fn prepare_actor_renderer_constructors(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        if !actor.data_attached {
            return Ok(());
        }
        if actor.animation.renderer_constructors.is_none() {
            let birth = crate::animation_colour::RendererConstructors {
                flags_59d: self.global_visual.renderer_constructor_flags(),
                // USA281E24..281EC8 temporarily sets global37F160 from +9bit5.
                force_shadow_volume: actor.attributes.is_some_and(|attr| attr.attach_flag),
            };
            let actor = self.actors.get_mut(id).unwrap();
            actor.animation.renderer_constructors = Some(birth);
            if let Some(state) = actor.animation.colours.as_mut() {
                state.initialize_renderer_constructors(birth);
                state.set_persistence_all(false);
            }
        }
        AnimationDriver::prepare_colour_model(&mut self.actors, assets, id)?;
        self.defer_particle_node_billboards(id);
        Ok(())
    }

    /// Existing field-entry API represents the settled post-load boundary.
    /// This completes only shared resources; it does not simulate elapsed game Runs.
    pub(crate) fn settle_entry_shared_models(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if !assets.character_file_source_owned() {
            return Ok(());
        }
        let previous = self.model_resources.fast();
        self.model_resources.set_fast(true);
        let result = (|| {
            self.prepare_pending_shared_model_reads(assets)?;
            self.run_shared_model_resources(assets)?;
            self.shared_model_load_check_stage(assets)
        })();
        self.model_resources.set_fast(previous);
        result?;
        self.hero_loading(assets)
    }
    pub(super) fn load_shared_actor_model(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        selector: u8,
        second: u8,
        auto_attach: bool,
    ) -> io::Result<i32> {
        self.load_shared_actor_model_with_scripts(assets, None, id, selector, second, auto_attach)
    }

    pub(super) fn load_shared_actor_model_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        selector: u8,
        second: u8,
        auto_attach: bool,
    ) -> io::Result<i32> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(-1);
        };

        if actor.clone_of.is_some() {
            return Ok(-2);
        }
        let previous = actor.modelling_selector.unwrap_or(0);
        if previous == selector {
            return Ok(1);
        }
        if second > 3 && selector != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "model animation-kind branch is unowned",
            ));
        }
        if !assets.character_file_source_owned() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "shared actor model source is unowned",
            ));
        }
        if previous != 0 {
            if actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                && actor.anim.running().is_some()
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "callback-active model detach requires suspended-controller ownership",
                ));
            }
            self.detach_animation_data_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                1 << 7,
                true,
            )?;
            self.require_loadcheck_actor(id)?;
            self.detach_shared_actor_model_resource(id);
            let model_detached =
                self.detach_actor_model_with_scripts(assets, interpreter.as_deref_mut(), id)?;
            if model_detached {
                self.actors.get_mut(id).unwrap().modelling_selector = None;
            }

            self.equipment_character_detached_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                0x201,
            )?;
        }
        self.actors
            .get_mut(id)
            .unwrap()
            .shared_model_load
            .get_or_insert(0);
        if selector == 0 {
            return Ok(1);
        }
        let character = self.actors.get(id).unwrap().number as u16;
        let flags = if second == 0 { 0 } else { 1 << (second - 1) };
        if second != 0 {
            let prefix = [0x400, 0xc00, 0x1400][usize::from(second - 1)];
            let set = prefix | u32::from(selector);
            if self.actors.get(id).unwrap().animation_slot(0).unwrap_or(0) != set {
                self.detach_animation_slots_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    1,
                )?;
                self.require_loadcheck_actor(id)?;
                let actor = self.actors.get_mut(id).unwrap();
                actor.set_animation_slot(0, set);
                actor.animation.loaded_sources[0] = None;
                *actor.shared_model_load.as_mut().unwrap() |= 4;
            }
        }
        let key = Key {
            character,
            selector: u16::from(selector),
        };
        let mut locator = SourceLocator {
            assets,
            packing: &self.packing_files,
        };
        let result = self
            .model_resources
            .load_model(key, flags, 1, &mut locator)?;
        if result < 0 {
            return Ok(-1);
        }
        let linked = Key {
            character,
            selector: u16::from(selector) | 0x1800,
        };
        let linked_exists = self
            .model_resources
            .animation(linked)
            .is_some_and(|node| node.file.status != 0);
        let actor = self.actors.get_mut(id).unwrap();
        actor.invalidate_model_facts();
        actor.modelling_selector = Some(selector);
        if result > 0 {
            actor.model_load = ModelLoadState::Idle;
            return Ok(1);
        }
        *actor.shared_model_load.as_mut().unwrap() |= 1 | if auto_attach { 0x800 } else { 0 };
        actor.model_load = ModelLoadState::Requested;
        if linked_exists {
            actor.set_animation_slot(7, u32::from(linked.selector));
            actor.animation.loaded_sources[7] = None;
        }
        Ok(0)
    }

    /// Model-only counted release after ordered animation-slot cleanup.
    /// Do not normalize bit1 back into slot7 here: a source-null slot can
    /// retain its selector even after its pending resource was released.
    pub(super) fn detach_shared_actor_model_resource(&mut self, id: ActorId) {
        let Some(actor) = self.actors.get(id) else {
            return;
        };
        let Some(pending) = actor.shared_model_load else {
            return;
        };
        if actor.clone_of.is_some() {
            return;
        }
        let selector = u16::from(actor.modelling_selector.unwrap_or(0));
        if pending & 1 != 0 || selector != 0 {
            self.model_resources.release_model(
                Key {
                    character: actor.number as u16,
                    selector,
                },
                1,
            );
        }
        let actor = self.actors.get_mut(id).unwrap();
        actor.shared_model_load = Some(pending & !0x801);
        actor.model_load = ModelLoadState::Idle;
    }

    /// Only manager resource releases; local handler detachment belongs to the caller.
    pub(super) fn detach_shared_actor_data(&mut self, id: ActorId, mode: u32) {
        let Some(actor) = self.actors.get(id) else {
            return;
        };
        let Some(mut pending) = actor.shared_model_load else {
            return;
        };
        if actor.clone_of.is_some() {
            return;
        }
        let mode = if mode & 1 != 0 { mode | 0x200 } else { mode };
        let character = actor.number as u16;
        for slot in 0..8u8 {
            let bit = 1u16 << (slot + 2);
            if mode & u32::from(bit) == 0 {
                continue;
            }
            let selector = actor.animation_slot(slot).unwrap_or(0) as u16;
            if pending & bit != 0 || selector != 0 {
                self.model_resources.release_animation(
                    Key {
                        character,
                        selector,
                    },
                    1,
                );
            }
            pending &= !bit;
        }
        if mode & 1 != 0 {
            let selector = u16::from(actor.modelling_selector.unwrap_or(0));
            if pending & 1 != 0 || selector != 0 {
                self.model_resources.release_model(
                    Key {
                        character,
                        selector,
                    },
                    1,
                );
            }
            pending &= !0x801;
        }
        let actor = self.actors.get_mut(id).unwrap();
        actor.shared_model_load = Some(pending);
        if pending & 1 == 0 {
            actor.model_load = ModelLoadState::Idle;
        }
    }

    /// USA2821B0: old selection detaches before replacement admission.
    pub(super) fn load_shared_actor_animation(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        slot: u8,
        selector: u16,
    ) -> io::Result<bool> {
        self.load_shared_actor_animation_with_scripts(assets, None, id, slot, selector)
    }

    pub(super) fn load_shared_actor_animation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        slot: u8,
        selector: u16,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(false);
        };
        if slot >= 8 || actor.animation.clone_source.is_some() {
            return Ok(false);
        }
        let previous = actor.animation_slot(slot).unwrap_or(0);
        if previous == u32::from(selector) {
            return Ok(true);
        }
        if !assets.character_file_source_owned() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "shared animation source is unowned",
            ));
        }
        let character = actor.number as u16;
        if previous != 0 {
            self.detach_animation_slots_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                1 << slot,
            )?;
            self.require_loadcheck_actor(id)?;
        }
        if selector == 0 {
            return Ok(true);
        }
        let mut locator = SourceLocator {
            assets,
            packing: &self.packing_files,
        };
        let result = self.model_resources.load_animation(
            Key {
                character,
                selector,
            },
            1,
            false,
            None,
            &mut locator,
        )?;
        if result < 0 {
            return Ok(false);
        }
        if result > 0 {
            self.attach_shared_actor_animation_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                slot,
                selector,
            )?;
        } else {
            let actor = self.actors.get_mut(id).unwrap();
            actor.set_animation_slot(slot, u32::from(selector));
            actor.animation.loaded_sources[usize::from(slot)] = None;
            *actor.shared_model_load.get_or_insert(0) |= 1 << (slot + 2);
        }
        Ok(true)
    }

    pub(super) fn attach_shared_actor_animation(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        slot: u8,
        selector: u16,
    ) -> io::Result<bool> {
        self.attach_shared_actor_animation_with_scripts(assets, None, id, slot, selector)
    }

    pub(super) fn attach_shared_actor_animation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        slot: u8,
        selector: u16,
    ) -> io::Result<bool> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("animation actor missing"))?;
        let key = Key {
            character: actor.number as u16,
            selector,
        };
        // Retain the actual shared buffer before releasing an old slot owner.
        let Some(source) = self
            .model_resources
            .animation(key)
            .filter(|node| node.file.status & 0x54 != 0)
            .and_then(|node| node.file.data.clone())
        else {
            return Ok(false);
        };
        if actor.animation.loaded_sources[usize::from(slot)].is_some() {
            // USA281720/281450: final argument0 enables old shared reference release.
            self.detach_animation_slots_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                1u32 << slot,
            )?;
            self.require_loadcheck_actor(id)?;
        }
        // CharacterAnim28E9A0 recognizes SLZ, not SLE. Decode per actor;
        // ordinary shared FileObject remains raw/status4.
        let source = if source.get(..3) == Some(b"SLZ") {
            let header = lycoris_formats::slz::Header::parse(&source)?;
            let payload = source
                .get(16..16 + header.compressed_size as usize)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "truncated actor animation")
                })?;
            std::sync::Arc::from(lycoris_formats::slz::decode_payload(
                payload,
                header.mode,
                header.raw_size as usize,
                128 * 1024 * 1024,
            )?)
        } else {
            source
        };
        let actor = self.actors.get_mut(id).unwrap();
        actor.set_animation_slot(slot, u32::from(selector));
        // AttachAnimationData 281740..281768 (from LoadAnimationData 2822D0,
        // CharacterRun 280874 and AttachData 281F3C): a kind 1/3 set makes the
        // slot's CMotionAtrb (MakeMotionAtrb 2BB960) from the data attached.
        if matches!(selector >> 10, 1 | 3) {
            actor.animation.motion_attributes[usize::from(slot)] =
                Some(super::fall_control::motion_attribute_bit(&source)?);
        }
        actor.animation.loaded_sources[usize::from(slot)] = Some(source);
        self.precreate_animation_with_scripts(assets, interpreter.as_deref_mut(), id, slot, 0)?;
        Ok(true)
    }

    pub(super) fn shared_model_load_check_stage(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let ids: Vec<_> = self
            .actors
            .iter()
            .filter(|actor| actor.shared_model_load.is_some())
            .map(|actor| actor.id)
            .collect();
        for id in ids {
            self.shared_model_load_check_actor(assets, id)?;
        }
        Ok(())
    }

    pub(super) fn shared_model_load_check_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        self.shared_model_load_check_actor_with_scripts(assets, None, id)
    }

    pub(super) fn shared_model_load_check_actor_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let Some(mut pending) = actor.shared_model_load else {
            return self.action_load_check_actor(id);
        };
        let character = actor.number as u16;
        if pending & 1 != 0 {
            let key = Key {
                character,
                selector: u16::from(actor.modelling_selector.unwrap_or(0)),
            };
            let status = self
                .model_resources
                .model(key)
                .map_or(0, |node| node.file.status);
            if status == 0 {
                pending &= !0x801;
            } else if status & 0x10 != 0 {
                if pending & 0x800 != 0 {
                    self.attach_actor_model_handler_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        true,
                    )?;
                    self.require_loadcheck_actor(id)?;
                }
                pending &= !0x801;
            }
        }
        // USA280770: action completion is between model and animation checks.
        self.action_load_check_actor(id)?;
        for slot in 0..8u8 {
            let bit = 1u16 << (slot + 2);
            if pending & bit == 0 {
                continue;
            }
            let selector = self
                .actors
                .get(id)
                .unwrap()
                .animation_slot(slot)
                .unwrap_or(0) as u16;
            let status = self
                .model_resources
                .animation(Key {
                    character,
                    selector,
                })
                .map_or(0, |node| node.file.status);
            if status == 0 {
                pending &= !bit;
            } else if status & 4 != 0 && pending & 1 == 0 {
                self.attach_shared_actor_animation_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    slot,
                    selector,
                )?;
                self.require_loadcheck_actor(id)?;
                pending &= !bit;
            }
        }
        let actor = self.actors.get_mut(id).unwrap();
        actor.shared_model_load = Some(pending);
        actor.model_load = if pending & 1 != 0 {
            ModelLoadState::Requested
        } else {
            ModelLoadState::Idle
        };
        Ok(())
    }
    fn require_loadcheck_actor(&self, id: ActorId) -> io::Result<()> {
        if self.actors.get(id).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "current character deleted or replaced during load-check callback",
            ));
        }
        Ok(())
    }

    pub(super) fn attach_actor_model_handler(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        no_render: bool,
    ) -> io::Result<bool> {
        self.attach_actor_model_handler_with_scripts(assets, None, id, no_render)
    }

    pub(super) fn attach_actor_model_handler_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        no_render: bool,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(false);
        };
        // USA281DC8..DDC refuses an existing handler before mask1 callbacks.
        if actor.data_attached {
            return Ok(false);
        }
        let shared = actor.shared_model_load.is_some();
        let selector = actor.modelling_selector.unwrap_or(0);
        if shared {
            let key = Key {
                character: actor.number as u16,
                selector: u16::from(selector),
            };
            let Ok(node) = self.model_resources.get_model(key) else {
                return Ok(false);
            };
            if node.file.data.is_none() || node.attributes.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "model allocation-failure attachment fallback is unowned",
                ));
            }
        }
        self.animation
            .reset_precreated_for_handler(&mut self.actors, id);
        if let Some(entry) = self.actors.get_mut(id) {
            entry.reset_model_face();
            entry.data_attached = true;
            entry.attach_move_collision_classes()?;

            entry.anim.set_data_attached();
            entry.render.no_render = no_render;
            entry.render.no_render_with_child = false;

            entry.arm_attach_dynamics_blend();
        }
        self.faces.detach_model(id);
        self.object_registration.register_actor(id)?;
        self.install_package_facts(assets, id)?;
        // The 757/2 console dump has hidden 1142's handler made at the PRS it
        // held when its model attached, before its first move dirtied it.
        // The make itself is not placed yet (hidden 3001 stays unmade); an
        // already made handler keeps its matrix, since +5C outlives models.
        if let Some(entry) = self.actors.get_mut(id)
            && entry.handler_made.is_none()
        {
            entry.handler_made = Some(
                entry
                    .animation
                    .applied
                    .scale_runtime_root(entry.world_matrix()),
            );
        }
        self.tail_model_attached(assets, id)?;
        self.ensure_actor_particle_tree(assets, id)?;
        if shared {
            let slot_attached = self.attach_shared_actor_animation_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                7,
                u16::from(selector) | 0x1800,
            )?;
            self.require_loadcheck_actor(id)?;
            self.animation.attach_shared_model_sub_animation(
                &mut self.actors,
                assets,
                id,
                slot_attached,
            )?;
            if let Some(mask) = self.actors.get_mut(id).unwrap().shared_model_load.as_mut() {
                *mask &= 0x0fff;
            }
        }

        self.equipment_character_attached_with_scripts(assets, interpreter.as_deref_mut(), id, 1)?;
        // USA sorted submanager callbacks: equipment2800 then AutoRate3000.
        self.equipment_fade_attach(assets, id)?;
        self.event_leave_character_attach(id);
        // USA282048 follows every sorted mask1 submanager callback.
        if let Some(actor) = self.actors.get_mut(id) {
            actor.setting_option_class();
        }
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/model_files/tests.rs"]
mod tests;
