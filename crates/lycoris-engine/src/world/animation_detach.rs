//! Release each selected source, then detach locally.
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
        // The manager tests the actor's clone link, then passes -1 to the LOCAL
        // detach. The animator may already be unlinked by an earlier animation-only detach.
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
        // The clone branch ignores the slot mask and unlinks clone controllers.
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
                // slot's synchronous cleanup.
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

            // Stopping the sub-animation deletes its controller even when the
            // controller lookup gave it this slot's cached table row, which the
            // table then still names.
            let mut freed_row = None;
            if actor.animation.sub.running().map_or(0, |block| block.slot) == slot {
                let sub = actor.animation.sub.running();
                self.animation.stop_sub_animation(&mut self.actors, id);
                if let Some(block) = sub
                    && self.actors.get(id).and_then(|actor| {
                        actor
                            .animation
                            .precreated_row_state(slot, block.index as usize)
                    }) == Some(crate::animation_precreate::PrecreatedRowState::Deleted)
                {
                    freed_row = Some(block.index);
                }
            }
            let source_present =
                self.actors.get(id).unwrap().animation.loaded_sources[usize::from(slot)].is_some();
            if source_present {
                // Precreating the slot's controllers then deletes that row
                // through the vtable its destructor left: the zero word at
                // +0x10 is a jump to address 0.
                if let Some(index) = freed_row {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM05",
                        format!(
                            "animation detach of cached slot {slot} deletes row {index}, which stopping the sub animation just freed: the delete goes through the vtable its destructor left, a jump to address 0"
                        ),
                        self.tick,
                    )
                    .into_error());
                }
                let actor = self.actors.get(id).unwrap();
                if actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE != 0
                    && actor.anim.running().is_some_and(|block| block.slot == slot)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "callback-active animation detach requires retained main-controller source ownership",
                    ));
                }
                // Keep the old source through both stop callbacks and table
                // retirement. This also keeps the equal-mode return.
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
