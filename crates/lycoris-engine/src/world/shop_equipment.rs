use super::*;

impl World {
    pub(super) fn apply_shop_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        character: u32,
        item: u16,
    ) -> io::Result<()> {
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        let table = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )?;
        let kind = table.record(u32::from(item))?.kind();
        self.apply_equipment_with_scripts(
            assets,
            interpreter.as_deref_mut(),
            EquipmentRequest {
                character: u16::try_from(character).unwrap_or(u16::MAX),
                variant: 0,
                item,
                update_inventory_equipment: true,
                equipment_flags: 1,
                display_type: kind,
                // CShopWindowBase::ItemEquip2F9D94..98 calls EquipAllType
                // with mode2 (stowed) in field and battle shops alike;
                // EquipmentRequest encodes native mode plus one.
                display_operation: 3,
            },
        )?;
        if kind != 2 {
            return Ok(());
        }
        let selector = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(character))
            .map(crate::personal::PersonalData::armor_model);
        let actor = self.actors.find(character, 0);
        let (Some(selector), Some(actor)) = (selector, actor) else {
            return Ok(());
        };
        let previous = self
            .actors
            .get(actor)
            .and_then(|actor| actor.modelling_selector);
        if previous == Some(selector) {
            return Ok(());
        }
        if self
            .actors
            .get(actor)
            .is_some_and(|entry| entry.shared_model_load.is_some())
        {
            let animation = if selector == 3 {
                3
            } else {
                self.actors
                    .get(actor)
                    .unwrap()
                    .animation_slot(1)
                    .map_or(1, |set| set & 0x3ff)
            };
            let reference = crate::commands::actor_semantics::ActorRef {
                index: actor.index,
                number: character,
                variant: 0,
            };
            self.apply_call_with_scripts(
                assets,
                RequestOrigin {
                    tick: self.tick,
                    slot: 0,
                    mode: 0,
                    script: 0,
                },
                0x20,
                crate::commands::actor_semantics::Call::DetachData {
                    actor: reference,
                    mode: u32::MAX,
                },
                &mut None,
                None,
                interpreter.as_deref_mut(),
            )?;
            if self.load_shared_actor_model_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                actor,
                selector,
                1,
                false,
            )? < 0
            {
                return Err(io::Error::other("equipment model source admission refused"));
            }
            self.load_shared_actor_animation_with_scripts(
                assets,
                interpreter,
                actor,
                1,
                (0x800 | animation) as u16,
            )?;
            return Ok(());
        }
        self.animation
            .stop_animation_slots(&mut self.actors, actor, 1);
        let set = 0x0400 | u32::from(selector);
        let source = match self.actors.get(actor).and_then(|actor| actor.file) {
            Some(file) => assets.animation_set_source(file.disk, set)?,
            None => None,
        };
        if let Some(actor) = self.actors.get_mut(actor) {
            actor.invalidate_model_facts();
            actor.reset_model_face();
            actor.modelling_selector = Some(selector);
            actor.model_load = if actor.file.is_some() {
                crate::actors::ModelLoadState::Requested
            } else {
                crate::actors::ModelLoadState::Idle
            };
            actor.set_animation_slot(0, set);
            // A kind 1 set's attach makes slot 0's CMotionAtrb (MakeMotionAtrb
            // 2BB960 via AttachAnimationData 281758).
            if let Some(bytes) = &source {
                actor.animation.motion_attributes[0] =
                    Some(super::fall_control::motion_attribute_bit(bytes)?);
            }
            actor.animation.loaded_sources[0] = source;
            actor.arm_attach_dynamics_blend();
        }
        self.faces.detach_model(actor);
        self.install_package_facts(assets, actor)
    }

    pub(super) fn finish_shop_equipment_load(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        if !self.messages.windows.shop_equipment_pending() {
            return Ok(());
        }
        // The shop retains its list while all character reads complete.
        if self.actors.iter().any(|actor| {
            actor
                .shared_model_load
                .is_some_and(|mask| mask & 0x3ff != 0)
                || actor.model_load != crate::actors::ModelLoadState::Idle
                || self
                    .action_bindings
                    .get(&actor.id)
                    .is_some_and(|binding| binding.pending)
        }) {
            return Ok(());
        }
        if let Some(id) = self
            .actors
            .find(u32::from(self.policy.current_character), 0)
            && !self.actors.get(id).unwrap().data_attached
            && self.attach_actor_model_handler_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                false,
            )?
        {
            self.precreate_animation_with_scripts(assets, interpreter, id, 0, 2)?;
            self.request_ez_motion(
                assets,
                id,
                crate::movement::EzMotionRequest {
                    request: 1,
                    play_speed: 0.0,
                    flags: 1,
                },
            )?;
        }
        self.messages.windows.finish_shop_equipment();
        Ok(())
    }
}
