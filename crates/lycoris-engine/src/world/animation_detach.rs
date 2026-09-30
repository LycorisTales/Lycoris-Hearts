//! USA2814C8 -> 28E7C0: release each selected source, then detach locally.
use super::*;

impl World {
    pub(super) fn detach_animation_slots_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mask: u32,
    ) -> io::Result<()> {
        self.detach_animation_slots_owned(assets, interpreter, id, mask, true, false)
    }

    pub(super) fn detach_local_animation_slots_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mask: u32,
    ) -> io::Result<()> {
        self.detach_animation_slots_owned(assets, interpreter, id, mask, false, false)
    }

    pub(super) fn detach_animation_data_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mask: u32,
        model_bit: bool,
    ) -> io::Result<()> {
        self.detach_animation_slots_owned(assets, interpreter, id, mask, true, model_bit)
    }

    fn detach_animation_slots_owned(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mask: u32,
        release_shared: bool,
        model_precreate: bool,
    ) -> io::Result<()> {
        if self.actors.get(id).is_none() {
            return Ok(());
        }
        // Manager28141C tests Actor+50, then passes -1 to LOCAL detach.
        // Animator+8 may already be unlinked by an earlier animation-only detach.
        let manager_clone = release_shared && self.actors.get(id).unwrap().clone_of.is_some();
        let mask = if manager_clone { 0xff } else { mask };
        let release_shared = release_shared && !manager_clone;
        let model_precreate = model_precreate && !manager_clone;
        if interpreter.is_none() {
            let actor = self.actors.get(id).unwrap();
            let main_slot = actor.anim.running().map_or(0, |block| block.slot);
            if actor.animation.clone_source.is_none()
                && mask & (1 << main_slot) != 0
                && actor.anim.data_attached()
                && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE == 0
                && actor.animation.script.requires_stop_interpreter()
            {
                // Host ownership refusal precedes resource mutation. Without
                // callbacks there can be no newly selected main during this loop.
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "animation detach requires the private-script interpreter",
                ));
            }
        }
        // Native clone arm ignores the slot mask and unlinks clone controllers.
        if self.actors.detach_clone_animation(id) {
            return Ok(());
        }
        for slot in 0..8u8 {
            if mask & (1 << slot) == 0 {
                if model_precreate {
                    self.precreate_animation_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        slot,
                        0,
                    )?;
                    if self.actors.get(id).is_none() {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "current character deleted or replaced during model-bit precreation cleanup",
                        ));
                    }
                }
                continue;
            }
            if release_shared {
                // Reread selector/pending state for each slot AFTER the previous
                // slot's synchronous cleanup, matching USA281438..28150C.
                self.detach_shared_actor_data(id, 1 << (slot + 2));
            }
            let actor = self.actors.get(id).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "animation detach actor was replaced",
                )
            })?;

            if actor.anim.running().map_or(0, |block| block.slot) == slot {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    crate::animation_script::stop_current(self, assets, interpreter, id)?;
                } else {
                    if actor.anim.data_attached()
                        && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE == 0
                        && actor.animation.script.requires_stop_interpreter()
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "animation detach requires the private-script interpreter",
                        ));
                    }
                    self.animation.stop_animation(&mut self.actors, id);
                }
            }
            let actor = self.actors.get(id).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "current character deleted or replaced during animation detach cleanup",
                )
            })?;

            if actor.animation.sub.running().map_or(0, |block| block.slot) == slot {
                let cached = actor.animation.sub.running().is_some()
                    && actor.animation.precreated_sources[usize::from(slot)].is_some();
                self.animation.stop_sub_animation(&mut self.actors, id);
                if cached {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "animation detach deleted a cached secondary controller whose table pointer remains stale",
                    ));
                }
            }
            let source_present =
                self.actors.get(id).unwrap().animation.loaded_sources[usize::from(slot)].is_some();
            if source_present {
                let actor = self.actors.get(id).unwrap();
                if actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                    && actor.anim.running().is_some_and(|block| block.slot == slot)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "callback-active animation detach requires retained main-controller source ownership",
                    ));
                }
                // Retain the old source through both stop callbacks and table
                // retirement. This also preserves the native equal-mode return.
                self.precreate_animation_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    slot,
                    0,
                )?;
                let actor = self.actors.get_mut(id).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported,
                        "current character deleted or replaced during animation precreation cleanup")
                })?;
                actor.animation.loaded_sources[usize::from(slot)] = None;
                actor.animation_sets[usize::from(slot)] = None;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/animation_detach/tests.rs"]
mod tests;
