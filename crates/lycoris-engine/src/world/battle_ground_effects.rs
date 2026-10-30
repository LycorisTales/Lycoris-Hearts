//! The formation navigator's native CChrGroundEffect smoke pulse.
use super::*;
use crate::commands::actor_semantics::Call;

impl World {
    /// Navigator3CC2F0 and HeroProcess385E30 set +F0 bit2 only if a
    /// ground-effect class exists.
    pub(super) fn battle_navigator_ground_pulse(&mut self, id: ActorId) -> io::Result<()> {
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| {
            actor.data_attached
                && actor.clone_of.is_none()
                && actor.attributes.is_some_and(|attr| attr.ground_effect)
        }) {
            actor.ground_navigator_pulse = true;
        }
        Ok(())
    }

    /// GroundEffect294410 lazily creates the shared4014/0 model1 actor.
    pub(super) fn battle_ground_effect_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<Option<ActorId>> {
        if let Some(id) = self.actors.find(4014, 0) {
            return Ok(Some(id));
        }
        let origin = RequestOrigin {
            tick: self.tick,
            slot: 0,
            mode: 0,
            script: 0,
        };
        let mut created = None;
        if !self.apply_call_with_scripts(
            assets,
            origin,
            0x20,
            Call::CreateCharacter {
                number: 4014,
                variant: 0,
                mask: 0,
            },
            &mut created,
            None,
            Some(interpreter),
        )? {
            return Ok(None);
        }
        let Some(id) = created else {
            return Ok(None);
        };
        let loaded =
            self.load_shared_actor_model_with_scripts(assets, Some(interpreter), id, 1, 0, false)?
                >= 0;
        if loaded
            && self.attach_actor_model_handler_with_scripts(assets, Some(interpreter), id, false)?
        {
            return Ok(Some(id));
        }
        self.remove_actor_with_scripts(assets, Some(interpreter), id)?;
        Ok(None)
    }

    #[cfg(test)]
    pub(super) fn battle_ground_pulses(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        self.battle_ground_pulses_selected(assets, interpreter, None, None)
    }

    pub(super) fn battle_ground_pulses_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        only: Option<ActorId>,
        origin: Option<super::ground_effect_audio::GroundEffectOrigin>,
    ) -> io::Result<()> {
        // GroundEffect294598 requires the slot0 background and Collision,
        // and2945E8 retains the pulse throughout the three-Run warmup.
        if self.map.slots.slots()[0].status == 0x2000 || self.map.data_map().is_none() {
            return Ok(());
        }
        let owners = self
            .actors
            .iter()
            .filter(|actor| {
                only.is_none_or(|id| actor.id == id)
                    && actor.ground_effect_enabled
                    && actor.ground_navigator_pulse
                    && actor.data_attached
                    && (only.is_some() || (!actor.render.no_render && actor.halt_mask == 0))
                    && actor.collision_present
                    && actor.ground_effect_warmup == 0
                    && actor.clone_of.is_none()
                    && actor.attributes.is_some_and(|attr| attr.ground_effect)
            })
            .map(|actor| actor.id)
            .collect::<Vec<_>>();
        for owner in owners {
            let origin = match origin {
                Some(origin) => origin,
                None => self.ground_effect_origin(assets, owner)?,
            };
            let position = origin.position;
            let yaw = origin.posture.yaw;
            // 295C88 clears the request even if subsequent allocation fails.
            self.actors
                .get_mut(owner)
                .ok_or_else(|| io::Error::other("required battle actor disappeared"))?
                .ground_navigator_pulse = false;
            let interpreter = interpreter
                .as_deref_mut()
                .ok_or_else(|| io::Error::other("ground smoke requires the session interpreter"))?;
            let Some(effect) = self.battle_ground_effect_actor(assets, interpreter)? else {
                continue;
            };
            let offset = crate::movement::rotate_local_step([0.0, -20.0, -40.0], 0.0, yaw);
            let origin = placement::Vector3::new(
                position.x + offset[0],
                position.y + offset[1],
                position.z + offset[2],
            );
            let name = *b"P_smoke01\0\0\0\0\0\0\0";
            // CChrEffectManager293A50 resets Euler to zero and sets the
            // emitter node's scale, then Emit receives the world position.
            if !self.battle_set_visual_node_transform(
                assets,
                effect,
                &name,
                None,
                Some([0.0, 0.0, 0.0, 1.0]),
                Some([0.1; 3]),
            )? {
                continue;
            }
            self.ensure_actor_particle_tree(assets, effect)?;
            self.particle_emit_request(
                effect,
                Some(name),
                1,
                Some(origin),
                Some(&mut interpreter.random),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pulse_waits_through_warmup_and_is_cleared_on_model_detach() -> io::Result<()> {
        let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
        world.map.displayed = Some(14);
        let CreateOutcome::Created(actor) = world.actors.create(1, 0, None, 0)? else {
            panic!("fixture actor missing");
        };
        let owner = world.actors.get_mut(actor).unwrap();
        owner.data_attached = true;
        owner.collision_present = true;
        owner.attributes = Some(crate::actors::AttributeFacts {
            ground_effect: true,
            ..Default::default()
        });
        owner.ground_effect_warmup = 3;
        world.battle_navigator_ground_pulse(actor)?;
        assert!(world.actors.get(actor).unwrap().ground_navigator_pulse);
        let saved = crate::checkpoint::WorldState::capture(&world);
        let mut restored = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
        saved.restore(&mut restored)?;
        restored.battle_ground_pulses(&mut NoAssets, None)?;
        assert!(restored.actors.get(actor).unwrap().ground_navigator_pulse);
        restored
            .actors
            .get_mut(actor)
            .unwrap()
            .invalidate_model_facts();
        assert!(!restored.actors.get(actor).unwrap().ground_navigator_pulse);
        assert!(world.actors.get(actor).unwrap().ground_navigator_pulse);
        Ok(())
    }

    #[test]
    fn scene_halt_follows_the_swapped_map_owner_and_survives_restore() -> io::Result<()> {
        let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
        world.map.slots =
            BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                map: index as u16 + 1,
                status: 4,
                flags: 2,
                resource: None,
            }));
        world.map.animation.set_halt(8, 8);
        assert!(world.swap_background_data(1, false)?);
        assert_eq!(world.map.animation.halt_byte(), 0);
        assert_eq!(world.map.secondary_animation_halts, [8, 0, 0]);
        world.map.animation.set_halt(2, 2);
        let saved = crate::checkpoint::WorldState::capture(&world);
        world.map.secondary_animation_halts = [0; 3];
        saved.restore(&mut world)?;
        assert!(world.swap_background_data(1, false)?);
        assert_eq!(world.map.animation.halt_byte(), 8);
        assert_eq!(world.map.secondary_animation_halts, [2, 0, 0]);
        assert!(world.delete_background_data(1)?);
        assert_eq!(world.map.secondary_animation_halts, [0; 3]);
        assert_eq!(world.map.animation.halt_byte(), 8);
        Ok(())
    }
}
