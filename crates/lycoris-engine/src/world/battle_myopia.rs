//! The myopia mosaic object task and the detached cure-emitter system task.
use super::*;
use crate::combat::myopia::{MyopiaCureParameters, MyopiaFrame, MyopiaMosaic};
use crate::particles::{Matrix, parameters::Volume};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MyopiaFilter {
    pub owner: ActorId,
    /// The controller's effect at construction; a missing effect does not
    /// prevent the filter.
    pub effect: Option<ActorId>,
    pub registration: u64,
    pub mosaic: MyopiaMosaic,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MyopiaCureSynchronizer {
    pub effect: ActorId,
    /// Handler tree slots remain stable when absolute particle indices retire.
    pub frozen_engine_frames: Vec<(usize, Matrix)>,
    pub selected_emitter: Option<usize>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleMyopia {
    /// Object manager insertion order is also filter submission order.
    pub filters: Vec<MyopiaFilter>,
    pub cures: Vec<MyopiaCureSynchronizer>,
}
impl BattleMyopia {
    pub fn retained_bytes(&self) -> usize {
        self.filters.capacity() * std::mem::size_of::<MyopiaFilter>()
            + self.cures.capacity() * std::mem::size_of::<MyopiaCureSynchronizer>()
            + self
                .cures
                .iter()
                .map(|task| {
                    task.frozen_engine_frames.capacity() * std::mem::size_of::<(usize, Matrix)>()
                })
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.filters.len() as u32);
        for filter in &self.filters {
            fold_actor(filter.owner, fold);
            match filter.effect {
                Some(effect) => fold_actor(effect, fold),
                None => {
                    fold(u32::MAX);
                    fold(u32::MAX);
                }
            }
            fold(filter.registration as u32);
            fold((filter.registration >> 32) as u32);
            filter.mosaic.fold_digest(fold);
        }
        fold(self.cures.len() as u32);
        for task in &self.cures {
            fold_actor(task.effect, fold);
            fold(task.selected_emitter.map_or(u32::MAX, |slot| slot as u32));
            fold(task.frozen_engine_frames.len() as u32);
            for (slot, matrix) in &task.frozen_engine_frames {
                fold(*slot as u32);
                for row in matrix {
                    for value in row {
                        fold(value.to_bits());
                    }
                }
            }
        }
    }
}
fn fold_actor(actor: ActorId, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.index));
    fold(actor.generation);
}

impl World {
    pub(super) fn battle_myopia_setup(
        &mut self,
        _assets: &mut dyn EventAssets,
        owner: ActorId,
        effect: Option<ActorId>,
        _carried_from_field: bool,
        neglect: bool,
    ) -> io::Result<()> {
        // Stage 0 runs once per controller and constructs that controller's
        // own filter, only for the current hero's instance 0. Deleting a
        // controller always deletes its filter, so no earlier filter of this
        // owner survives into a new controller.
        self.battle
            .myopia
            .filters
            .retain(|filter| filter.owner != owner && self.actors.get(filter.owner).is_some());
        if self
            .battle
            .character(owner)
            .is_some_and(|character| character.controlled_hero)
        {
            let registration = self.object_registration.allocate()?;
            self.battle.myopia.filters.push(MyopiaFilter {
                owner,
                effect,
                registration,
                mosaic: MyopiaMosaic::new(true, neglect),
            });
        }
        Ok(())
    }
    pub(super) fn battle_myopia_neglect(&mut self, owner: ActorId, value: bool) {
        if let Some(filter) = self
            .battle
            .myopia
            .filters
            .iter_mut()
            .find(|filter| filter.owner == owner)
        {
            filter.mosaic.set_neglect(value);
        }
    }
    /// Deleting the myopia removes its filter independently of the effect handler.
    pub(super) fn battle_myopia_clear(&mut self, owner: ActorId) {
        self.battle
            .myopia
            .filters
            .retain(|filter| filter.owner != owner);
    }
    /// Object task level 4: the base draw-delay counter runs even when paused;
    /// the controller's fixed 1/30 clock pauses.
    pub(crate) fn battle_myopia_mosaic_run(&mut self, paused: bool) {
        self.battle
            .myopia
            .filters
            .retain(|filter| self.actors.get(filter.owner).is_some());
        for filter in &mut self.battle.myopia.filters {
            if self.object_registration.admitted(filter.registration) {
                filter.mosaic.run(paused);
            }
        }
    }
    pub fn battle_myopia_frame(&self) -> Option<MyopiaFrame> {
        let mut filters = self.battle.myopia.filters.iter().filter_map(|filter| {
            filter.mosaic.frame().map(|mut frame| {
                frame.registration = filter.registration;
                frame
            })
        });
        let mut frame = filters.next()?;
        for filter in filters {
            frame.extra_intensities[usize::from(frame.extra_count)] = filter.intensity;
            frame.extra_registrations[usize::from(frame.extra_count)] = filter.registration;
            frame.extra_count += 1;
        }
        Some(frame)
    }
    pub(super) fn battle_myopia_cure(
        &mut self,
        assets: &mut dyn EventAssets,
        owner: ActorId,
        effect: ActorId,
    ) -> io::Result<()> {
        // The cure always removes the kept filter, even when the owner is
        // no longer the controlled hero at cure time.
        self.battle_myopia_clear(owner);
        let hero = self
            .battle
            .character(owner)
            .is_some_and(|character| character.controlled_hero);
        self.battle_visual_motion(effect, if hero { 4 } else { 2 }, 7, 0, 1.0)?;
        if !hero {
            return Ok(());
        }
        self.ensure_actor_particle_tree(assets, effect)?;
        let frame = self
            .camera_system
            .frame
            .ok_or_else(|| io::Error::other("Myopia cure has no native camera frame"))?;
        let parameters = MyopiaCureParameters::from_lens(
            frame.near_z,
            frame.scale_254,
            frame.scale_258,
            frame.angle_260,
            self.display_option().widescreen(),
        );
        self.battle_myopia_effect_position(effect)?;
        let mut task = MyopiaCureSynchronizer {
            effect,
            frozen_engine_frames: Vec::new(),
            selected_emitter: None,
        };
        // The constructor edits only the particles its handler holds, and
        // finds P_mosaicbreak01 by name, skipping the box setup when it is
        // absent. A handler with no tree (absent, or refused by the
        // decoder/budget, already noted at install) finds nothing and edits
        // nothing; the task is still registered, so the cure never stops the
        // frame.
        if let Some(owner) = self
            .actor_particle_owners
            .iter()
            .find(|owner| owner.actor == effect)
            && !owner.particle_tree_refused
            && let Some(pack) = &owner.pack
        {
            for (slot, emitter_index) in owner.emitters.iter().copied().enumerate() {
                let node = pack.tree.get(slot).ok_or_else(|| {
                    io::Error::other("Myopia cure particle tree is not parallel to its slots")
                })?;
                let Some(emitter) = self.particles.emitters.get_mut(emitter_index) else {
                    return Err(io::Error::other(
                        "Myopia cure has a stale particle tree slot",
                    ));
                };
                let Some(engine) = self.particles.engines.get_mut(emitter.engine) else {
                    return Err(io::Error::other("Myopia cure has a stale particle engine"));
                };
                // The constructor clears every particle's follow bit and
                // engine parent, preserving the current engine matrix.
                emitter.parameters.follow_node = false;
                if !node.parameters.together {
                    task.frozen_engine_frames.push((slot, engine.matrix));
                    engine.follows_node = false;
                }
                if task.selected_emitter.is_none()
                    && owner
                        .names
                        .get(node.node_index)
                        .is_some_and(|name| name == &mosaic_break_name())
                {
                    task.selected_emitter = Some(slot);
                }
            }
            if let Some(slot) = task.selected_emitter {
                let emitter_index = owner.emitters[slot];
                let emitter = &mut self.particles.emitters[emitter_index];
                emitter.parameters.volume = Volume::Box;
                emitter.parameters.extent = parameters.emission_extent;
                emitter.parameters.falloff = 0.0;
                for value in emitter
                    .parameters
                    .scale
                    .iter_mut()
                    .chain(&mut emitter.parameters.scale_speed)
                {
                    *value *= parameters.texture_scale_multiplier;
                }
                // Only P_mosaicbreak01 receives its original hierarchy
                // parent again; all other engines remain detached.
                emitter.parameters.follow_node = true;
                if !pack.tree[slot].parameters.together {
                    self.particles.engines[emitter.engine].follows_node = true;
                }
            }
        }
        self.battle.myopia.cures.push(task);
        Ok(())
    }
    fn battle_myopia_effect_position(&mut self, effect: ActorId) -> io::Result<()> {
        let frame = self
            .camera_system
            .frame
            .ok_or_else(|| io::Error::other("Myopia cure task has no native camera frame"))?;
        let position =
            crate::dynamics::transform_point(&frame.world, [0.0, 0.0, frame.near_z + 50.0]);
        if let Some(actor) = self.actors.get_mut(effect) {
            actor.set_local_position(Vector3::new(position[0], position[1], position[2]));
            actor.run_display_matrix();
        }
        Ok(())
    }
    /// The cure-emitter synchronizer, system task level 12. Its only lifetime
    /// condition is the handler's character-release notification.
    pub(crate) fn battle_myopia_cure_run(&mut self) -> io::Result<()> {
        self.battle
            .myopia
            .cures
            .retain(|task| self.actors.get(task.effect).is_some());
        let effects = self
            .battle
            .myopia
            .cures
            .iter()
            .filter(|task| {
                self.scheduled_visuals.is_none() || self.scheduled_cures.contains(&task.effect)
            })
            .map(|task| task.effect)
            .collect::<Vec<_>>();
        for effect in effects {
            self.battle_myopia_effect_position(effect)?;
        }
        Ok(())
    }
    /// Called after every ordinary actor-particle pose, including immediate
    /// emission. The particle's pointer detachment outlives the ailment controller.
    pub(super) fn battle_myopia_particle_frame(&mut self, owner_index: usize) {
        let Some(owner) = self.actor_particle_owners.get(owner_index) else {
            return;
        };
        for task in self
            .battle
            .myopia
            .cures
            .iter()
            .filter(|task| task.effect == owner.actor)
        {
            let selected_engine = task
                .selected_emitter
                .filter(|selected| {
                    task.frozen_engine_frames
                        .iter()
                        .any(|(slot, _)| slot == selected)
                })
                .and_then(|slot| owner.emitters.get(slot))
                .and_then(|index| self.particles.emitters.get(*index))
                .map(|emitter| emitter.engine);
            for (slot, frozen) in &task.frozen_engine_frames {
                let Some(index) = owner.emitters.get(*slot).copied() else {
                    continue;
                };
                let Some(emitter) = self.particles.emitters.get(index) else {
                    continue;
                };
                if Some(emitter.engine) == selected_engine {
                    continue;
                }
                self.particles
                    .set_live_frame(index, emitter.frame.emitter, Some(*frozen));
            }
            if selected_engine.is_some()
                && let Some(slot) = task.selected_emitter
                && let Some(index) = owner.emitters.get(slot).copied()
                && let Some(emitter) = self.particles.emitters.get(index)
            {
                let live = emitter.frame.emitter;
                self.particles.set_live_frame(index, live, Some(live));
            }
            // Together particles share their owner's engine. Refresh every
            // inverse only after all frozen and restored matrices are final;
            // a together slot may precede its engine owner in the tree.
            for index in owner.emitters.iter().copied() {
                if let Some(emitter) = self.particles.emitters.get(index) {
                    self.particles
                        .set_live_frame(index, emitter.frame.emitter, None);
                }
            }
        }
    }
}
fn mosaic_break_name() -> [u8; 16] {
    *b"P_mosaicbreak01\0"
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_myopia.rs"]
mod tests;
