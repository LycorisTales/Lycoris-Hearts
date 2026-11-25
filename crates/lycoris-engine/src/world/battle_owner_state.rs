//! Battle motion freeze and renderer persistence owners.
use super::{EventAssets, World};
use crate::{
    actors::ActorId, animation_driver::AnimationDriver, commands::actor_requests::FallControl,
    fall_control::NativeQuad, interpreter::Interpreter,
};
use std::io;

fn absent(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl World {
    pub(crate) fn battle_on_motion_freeze_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        mask: u8,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<bool> {
        if mask == 0 {
            return Ok(false);
        }
        let old = self
            .battle
            .character(id)
            .ok_or_else(|| absent("motion freeze character is absent"))?
            .action
            .freeze_flags;
        if old == 0 {
            // Without a field body there is no signal to keep and nothing to
            // stop; the motion latches reset all the same.
            let mut saved = None;
            if let Some(actor) = self.actors.get(id) {
                // The "BustupBase" signal is zero without the controller; a
                // present signal gains 0.01.
                let signal = if let Some(address) = actor.animation.clip {
                    actor
                        .animation
                        .controller_source(address)
                        .signal(assets, address, b"BustupBase", actor.anim.counter())?
                        .map_or(0.0, |signal| signal + f32::from_bits(0x3c23_d70a))
                } else {
                    0.0
                };
                if let Some(interpreter) = interpreter {
                    crate::animation_script::stop_current(self, assets, interpreter, id)?;
                } else {
                    if actor.anim.data_attached()
                        && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE == 0
                        && actor.animation.script.requires_stop_interpreter()
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "motion freeze needs the animation script interpreter",
                        ));
                    }
                    self.animation.stop_animation(&mut self.actors, id);
                }
                saved = Some(signal);
            }
            let plugin = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("motion freeze plugin is absent"))?;
            if let Some(signal) = saved {
                plugin.freeze_saved_frame = signal;
            }
            plugin.bend_replay_time = 0.0;
            plugin.observed_direct_count = 0;
            plugin.pending_motion_group = None;
            if let Some(actor) = self.actors.get_mut(id) {
                actor.animation.field_immediate = None;
            }
            let action = &mut self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("motion freeze character was deleted"))?
                .action;
            // Zero is stored, not the FF sentinel represented by None.
            action.pending_kind = Some(0);
            action.priority_floor = Some(0);
        }
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("motion freeze character was deleted"))?
            .action
            .freeze_flags |= mask;
        // The Standard action plugin also ends any attack move on the first
        // freeze.
        if old == 0
            && self
                .battle
                .plugins
                .get(&id)
                .is_some_and(|plugin| plugin.ids[2] == 0x301)
        {
            let mut effects = Vec::new();
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("motion freeze character was deleted"))?
                .action
                .stop_attack_move(true, &mut effects);
            for effect in &effects {
                self.battle_control_action_effect(assets, id, effect)?;
            }
        }
        Ok(old == 0)
    }

    pub(crate) fn battle_off_motion_freeze(&mut self, id: ActorId, mask: u8) -> io::Result<bool> {
        Ok(self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("motion unfreeze character is absent"))?
            .action
            .off_freeze_flag(mask))
    }

    pub(crate) fn battle_ailment_owner_freeze_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        frozen: bool,
        exclude_particles: bool,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        if frozen {
            self.battle_on_motion_freeze_with_scripts(assets, id, 2, interpreter)?;
        } else {
            self.battle_off_motion_freeze(id, 2)?;
        }
        let flag = if frozen { 2 } else { 0 };
        for child in self.battle_ailment_children(id) {
            if let Some(actor) = self.actors.get_mut(child) {
                actor.animation.halt_flags_90 = (actor.animation.halt_flags_90 & !2) | flag;
                if frozen {
                    actor.animation.clear_motion_proxy();
                    actor.anim.set_root_delta([0.0; 3]);
                }
            }
        }
        if frozen {
            if self
                .actors
                .get(id)
                .and_then(|actor| actor.fall.as_ref())
                .is_some_and(|fall| fall.section == 1)
            {
                self.apply_fall_control(assets, id, FallControl::FallStartDefault)?;
            }
            if self
                .actors
                .get(id)
                .and_then(|actor| actor.fall.as_ref())
                .is_some_and(|fall| (10..=12).contains(&fall.section))
            {
                let actor = self
                    .actors
                    .get_mut(id)
                    .ok_or_else(|| absent("freeze Fall actor disappeared"))?;
                // The collision's prior velocity.
                let mut velocity = if actor.collision_present {
                    actor.floor.previous_velocity
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
                if velocity[1] >= 0.0 {
                    velocity[1] = f32::from_bits(0xba83_126f);
                }
                let context = super::fall_control::actor_context(actor);
                if let Some(fall) = actor.fall.as_mut() {
                    fall.set_inertia(NativeQuad::from_f32(velocity), false, false, &context)?;
                }
                self.apply_fall_control(assets, id, FallControl::FallStartDefault)?;
            }
        }
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.movement.frozen = frozen;
        }
        if !exclude_particles {
            if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.option_present) {
                // Face suspend and eye halt.
                actor.head_look.eye.halt = (actor.head_look.eye.halt & !2) | flag;
                self.faces.set_suspend_mask(id, flag, 2);
            }
            self.ensure_actor_particle_tree(assets, id)?;
            if let Some(owner) = self
                .actor_particle_owners
                .iter()
                .find(|owner| owner.actor == id)
            {
                for emitter in &owner.emitters {
                    self.particles.set_emitter_halt(*emitter, flag, 2);
                }
            }
            if let Some(rig) = self
                .actors
                .get_mut(id)
                .and_then(|actor| actor.dynamics.as_mut())
            {
                rig.rig.set_native_halt(flag, 2);
            }
        }
        Ok(())
    }

    pub(crate) fn battle_ailment_persistence(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        enabled: bool,
    ) -> io::Result<()> {
        self.set_actor_persistence(assets, id, enabled, true)
    }

    pub(crate) fn set_actor_persistence(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        enabled: bool,
        with_children: bool,
    ) -> io::Result<()> {
        let ids = if with_children {
            self.battle_ailment_children(id)
        } else {
            vec![id]
        };
        for id in ids {
            AnimationDriver::prepare_colour_model(&mut self.actors, assets, id)?;
            if let Some(model) = self
                .actors
                .get_mut(id)
                .and_then(|actor| actor.animation.colours.as_mut())
            {
                model.set_persistence_all(enabled);
            }
        }
        Ok(())
    }
}
