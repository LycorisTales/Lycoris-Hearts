use super::*;
use crate::accuracy::{AccuracyPolicy, UnsupportedBehavior};
use crate::animation_colour::{CloneControllerMode, ModelColourState};
use crate::animation_precreate::modifiers::{
    native_failed_row_cursor, prepare_native_modifier_row,
};

impl ActorAnimation {
    /// Clone2A58BC..2A58E0 creates main then sub immediately, without sampling.
    /// Call on a candidate so unsupported binding cannot partially publish it.
    pub(crate) fn prepare_clone_bindings(
        &mut self,
        source: &ActorAnimation,
        main: Option<ClipAddress>,
        sub: Option<ClipAddress>,
    ) -> Result<(), &'static str> {
        let serials = (source.switches, source.sub.serial());
        let previous = self.clone_controller_serials;
        for second in [false, true] {
            let address = if second { sub } else { main };
            let changed = previous.is_none_or(|old| {
                if second {
                    old.1 != serials.1
                } else {
                    old.0 != serials.0
                }
            }) || if second {
                self.sub_clip != sub
            } else {
                self.clip != main
            };
            if changed {
                if address.is_some() {
                    match (&source.colours, &mut self.colours) {
                        (Some(origin), Some(destination)) => {
                            if origin.clone_controller_mode(second)?
                                == CloneControllerMode::Recreate
                            {
                                let tracks = if second {
                                    origin.sub_tracks.as_ref()
                                } else {
                                    origin.main_tracks.as_ref()
                                }
                                .ok_or("clone source tracks unavailable")?;
                                if native_failed_row_cursor(destination, tracks, second).is_some() {
                                    return Err("clone native constructor has no allocation arm");
                                }
                                let row = prepare_native_modifier_row(
                                    destination,
                                    tracks,
                                    &self.modifiers.layout(),
                                    self.texture_modifiers.layout(),
                                    self.collision_fields.layout(),
                                    second,
                                )?;
                                let controller = row.controller;
                                destination.name_cursor = controller.final_cursor;
                                if second {
                                    destination.sub_tracks = Some(controller.tracks);
                                    destination.sub_entries = Some(controller.entries);
                                    destination.sub_targets = Some(controller.targets);
                                    destination.sub_flags = origin.sub_flags;
                                } else {
                                    destination.main_tracks = Some(controller.tracks);
                                    destination.main_entries = Some(controller.entries);
                                    destination.main_targets = Some(controller.targets);
                                    destination.main_flags = origin.main_flags;
                                }
                            } else {
                                destination.clone_controller_from(origin, second)?;
                            }
                        }
                        (None, None) => {} // Provider without model metadata; no native model claim.
                        _ => {
                            return Err("clone model owner missing");
                        }
                    }
                } else if let Some(state) = &mut self.colours {
                    clear_controller(state, second);
                }
                if let Some(state) = self.colours.as_ref() {
                    self.modifiers.bind_current(state, second)?;
                    self.texture_modifiers.bind_current(state, second)?;
                    self.collision_fields.bind_current(state, second)?;
                }
                if second {
                    self.sub_pose.reset_controller_apply_state();
                } else {
                    if address.is_some() {
                        self.publication_flags_91.clear_root_only_on_switch();
                    }
                    self.main_pose.reset_controller_apply_state();
                }
            }
        }
        self.clip = main;
        self.sub_clip = sub;
        self.root_track = source.root_track;
        self.root_rotation_track = source.root_rotation_track;
        self.clone_controller_serials = Some(serials);
        Ok(())
    }

    /// Destroy controller-local metadata, never the model values it last wrote.
    pub(crate) fn clear_controller_lifetime(&mut self, sub: bool) {
        if let Some(state) = &mut self.colours {
            clear_controller(state, sub);
        }
        if sub {
            self.sub_clip = None;
            self.sub_frame = 0.0;
            self.sub_pose.reset_controller_apply_state();
            self.sub_overlay = Overlay::default();
        } else {
            self.clip = None;
            self.field_pending_stop = None;
            self.main_pose.reset_controller_apply_state();
        }
    }
}

impl AnimationDriver {
    /// StopAnimation2A4D60..2A4D98 and StopSub2A4C30..2A4C68 clear
    /// destination controller pointers synchronously, independently of Run gates.
    pub(crate) fn stop_clone_controllers(actors: &mut ActorStore, source: ActorId, sub: bool) {
        let ids: Vec<_> = actors
            .animation_clones_of(source)
            .map(|actor| actor.id)
            .collect();
        for id in ids {
            actors
                .get_mut(id)
                .unwrap()
                .animation
                .clear_controller_lifetime(sub);
        }
    }

    /// AttachHandler2A5BB0 requests mode0 on all slots only when the old
    /// handler exists. Mode0 slots are no-ops; loaded source data survives.
    pub(crate) fn reset_precreated_for_handler(&mut self, actors: &mut ActorStore, id: ActorId) {
        let Some(actor) = actors.get(id) else {
            return;
        };
        if !actor.anim.data_attached() {
            return;
        }
        let mask = actor
            .animation
            .precreated_sources
            .iter()
            .enumerate()
            .fold(0u32, |mask, (slot, table)| {
                mask | (u32::from(table.is_some()) << slot)
            });
        let main = actor.anim.running().map(|block| block.slot);
        let sub = actor.animation.sub.running().map(|block| block.slot);
        for slot in 0..8u8 {
            if mask & (1 << slot) == 0 {
                continue;
            }
            if main == Some(slot) {
                self.stop_animation(actors, id);
            }
            if sub == Some(slot) {
                self.stop_sub_animation(actors, id);
            }
            actors.get_mut(id).unwrap().animation.precreated_sources[usize::from(slot)] = None;
        }
    }

    /// DetachData2A5928..2A59BC visits slots0..7, main before sub
    /// when both reference the same slot. Read slot identities before mutation.
    pub(crate) fn stop_animation_slots(&mut self, actors: &mut ActorStore, id: ActorId, mask: u32) {
        if actors.detach_clone_animation(id) {
            return;
        }
        let Some(actor) = actors.get(id) else {
            return;
        };
        let main = actor.anim.running().map(|block| block.slot);
        let sub = actor.animation.sub.running().map(|block| block.slot);
        for slot in 0..8u8 {
            if mask & (1 << slot) == 0 {
                continue;
            }
            if main == Some(slot) {
                self.stop_animation(actors, id);
            }
            if sub == Some(slot) {
                self.stop_sub_animation(actors, id);
            }
            if let Some(actor) = actors.get_mut(id) {
                actor.animation.precreated_sources[usize::from(slot)] = None;
                actor.animation.loaded_sources[usize::from(slot)] = None;
            }
        }
    }

    pub fn stop_animation(&mut self, actors: &mut ActorStore, id: ActorId) -> bool {
        let Some(actor) = actors.get_mut(id) else {
            return false;
        };
        // Native2A4CE4..2A4D08 refuses absent animation handler or clone.
        if !actor.anim.data_attached() || actor.animation.clone_source.is_some() {
            return false;
        }

        actor.animation.field_immediate = None;
        actor.animation.field_deferred = None;
        actor.animation.field_lasting = None;
        actor.animation.field_pending_stop = None;
        actor.animation.direct_motion_count = 0;
        actor.animation.motion_status = 0;
        if actor.anim.defer_script_stop() {
            return true;
        }

        if let Some(block) = actor.anim.running()
            && let Some(table) = actor
                .animation
                .precreated_sources
                .get_mut(usize::from(block.slot))
                .and_then(Option::as_mut)
            && table.stop_main(block.index as usize).is_err()
        {
            // A deleted cached row is a stale native pointer, not a live
            // controller we can safely tear down or reconstruct.
            return false;
        }
        actor.anim.stop();
        actor.animation.clear_controller_lifetime(false);
        Self::stop_clone_controllers(actors, id, false);
        true
    }

    pub fn animation_proc_clone(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        source: ActorId,
    ) -> io::Result<()> {
        let clones: Vec<_> = actors
            .animation_clones_of(source)
            .map(|actor| actor.id)
            .collect();
        if clones.is_empty() {
            return Ok(());
        }
        let Some(origin) = actors.get(source) else {
            return Ok(());
        };
        if origin.animation.halt_flags_90 != 0 {
            return Ok(());
        }
        let main = origin.anim.running().and(origin.animation.clip);
        let sub = origin
            .animation
            .sub
            .running()
            .and(origin.animation.sub_clip);
        let frame = origin.anim.counter();
        let sub_frame = origin.animation.sub.counter(); // AFTER source advance/wrap/stop.
        let blend = origin.anim.blend();
        let source_state = origin.animation.clone();
        for id in clones {
            let Some(actor) = actors.get(id) else {
                continue;
            };
            // Candidate preserves the complete destination on an unowned later
            // channel. Source state is never installed as destination state.
            let mut next = actor.animation.clone();
            let result = self.sample_clone_controllers(
                assets,
                id,
                actor.modelling_selector,
                actor.file.map(|file| file.disk),
                &source_state,
                main,
                sub,
                frame,
                sub_frame,
                blend,
                &mut next,
            );
            if let Err(error) = result {
                if self.accuracy == AccuracyPolicy::Preview
                    && error
                        .get_ref()
                        .is_some_and(|e| e.is::<UnsupportedBehavior>())
                {
                    if let Some(address) = main.or(sub) {
                        self.note(AnimationDiagnostic::ColourWriteUnowned {
                            actor: id,
                            address,
                            reason: "clone controller evaluation refused; destination preserved",
                        });
                    }
                    continue;
                }
                return Err(error);
            }
            if main.is_some() {
                self.stats.poses_sampled = self.stats.poses_sampled.saturating_add(1);
                if frame < 0.0 && next.main_pose.blend() > 0.0 {
                    self.stats.blended_ticks = self.stats.blended_ticks.saturating_add(1);
                }
            }
            if sub.is_some() {
                self.stats.sub_poses_sampled = self.stats.sub_poses_sampled.saturating_add(1);
                self.stats.sub_tracks_overlaid = self
                    .stats
                    .sub_tracks_overlaid
                    .saturating_add(next.sub_overlay.tracks as u64);
                self.stats.sub_lanes_overlaid = self
                    .stats
                    .sub_lanes_overlaid
                    .saturating_add(next.sub_overlay.lanes as u64);
            }
            if let Some(actor) = actors.get_mut(id) {
                actor.animation = next;
            }
        }
        Ok(())
    }

    fn clone_gap(&self, id: ActorId, reason: impl std::fmt::Display) -> io::Error {
        UnsupportedBehavior::new(
            "AM11",
            format!("clone slot {}: {reason}", id.index),
            self.accuracy_tick,
        )
        .into_error()
    }

    fn prepare_clone_controllers(
        &self,
        id: ActorId,
        source: &ActorAnimation,
        main: Option<ClipAddress>,
        sub: Option<ClipAddress>,
        next: &mut ActorAnimation,
    ) -> io::Result<()> {
        next.prepare_clone_bindings(source, main, sub)
            .map_err(|reason| self.clone_gap(id, reason))
    }

    /// Main2A40C8 and sub2A50A8 rebuild clone controllers at the switch,
    /// before any later source/clone sample and irrespective of Run halt.
    pub(crate) fn rebuild_clone_controllers(
        &mut self,
        actors: &mut ActorStore,
        source: ActorId,
    ) -> io::Result<()> {
        let clones: Vec<_> = actors
            .animation_clones_of(source)
            .map(|actor| actor.id)
            .collect();
        if clones.is_empty() {
            return Ok(());
        }
        let Some(origin) = actors.get(source) else {
            return Ok(());
        };
        let main = origin.anim.running().and(origin.animation.clip);
        let sub = origin
            .animation
            .sub
            .running()
            .and(origin.animation.sub_clip);
        let source_state = origin.animation.clone();
        for id in clones {
            let Some(actor) = actors.get(id) else {
                continue;
            };
            let mut next = actor.animation.clone();
            if let Err(error) =
                self.prepare_clone_controllers(id, &source_state, main, sub, &mut next)
            {
                if self.accuracy == AccuracyPolicy::Preview
                    && error
                        .get_ref()
                        .is_some_and(|e| e.is::<UnsupportedBehavior>())
                {
                    if let Some(address) = main.or(sub) {
                        self.note(AnimationDiagnostic::ColourWriteUnowned {
                            actor: id,
                            address,
                            reason: "clone controller rebuild refused; destination preserved",
                        });
                    }
                    continue;
                }
                return Err(error);
            }
            if let Some(actor) = actors.get_mut(id) {
                actor.animation = next;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn sample_clone_controllers(
        &mut self,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        model: Option<u8>,
        model_disk: Option<DiskIndex>,
        source: &ActorAnimation,
        main: Option<ClipAddress>,
        sub: Option<ClipAddress>,
        frame: f32,
        sub_frame: f32,
        blend: f32,
        next: &mut ActorAnimation,
    ) -> io::Result<()> {
        self.prepare_clone_controllers(id, source, main, sub, next)?;
        if let Some(address) = main {
            // USA28CAD8..28CB24 samples the clone controller at the source
            // counter. Each controller retains its own +6A apply-once latch;
            // the provider filters individual stores, including complements.
            let mode = match source.colours.as_ref() {
                Some(state) => Some(
                    state
                        .clone_controller_mode(false)
                        .map_err(|reason| self.clone_gap(id, reason))?,
                ),
                None => None,
            };
            let shared_complement =
                frame < 0.0 && blend > 0.0 && mode == Some(CloneControllerMode::ShareInterfaces);
            if frame < 0.0 && blend > 0.0 && mode.is_none() {
                return Err(
                    self.clone_gap(id, "negative main frame requires controller clone mode")
                );
            }
            let request = PoseRequest {
                clip: address,
                model_selector: model,
                frame,
                blend: if shared_complement { blend } else { 0.0 },
                snapshot: shared_complement.then_some(&source.complement),
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: next
                    .colours
                    .as_ref()
                    .map(|model| (&next.applied, model, model_disk.unwrap_or(address.disk))),
            };
            let outcome = source
                .controller_source(address)
                .sample(assets, request, &mut next.main_pose)?
                .ok_or_else(|| self.clone_gap(id, "main sample unavailable"))?;
            self.check_clone_sample(id, outcome)?;
            next.main_pose
                .record(address, frame, request.blend, outcome);
            if frame.partial_cmp(&0.0) != Some(std::cmp::Ordering::Less) {
                next.main_pose.mark_controller_nonnegative_applied();
            }
            apply_clone_sample(next, false).map_err(|reason| self.clone_gap(id, reason))?;
            next.pose.copy_sample_from(&next.main_pose)?;
        }
        if let Some(address) = sub {
            let request = PoseRequest {
                clip: address,
                model_selector: model,
                frame: sub_frame,
                blend: 0.0,
                snapshot: None,
                include_script_only: false,
                second_controller: true,
                root_only_entries: None,
                link_context: next
                    .colours
                    .as_ref()
                    .map(|model| (&next.applied, model, model_disk.unwrap_or(address.disk))),
            };
            let outcome = source
                .controller_source(address)
                .sample(assets, request, &mut next.sub_pose)?
                .ok_or_else(|| self.clone_gap(id, "sub sample unavailable"))?;
            self.check_clone_sample(id, outcome)?;
            if self.accuracy == AccuracyPolicy::Strict
                && next
                    .sub_pose
                    .rows()
                    .iter()
                    .any(|row| row.colour_rate_lanes != 0 && row.colour_rate_lanes != 15)
            {
                return Err(self.clone_gap(
                    id,
                    "partial sub colour construction/particle ownership remains unqualified",
                ));
            }
            next.sub_pose.record(address, sub_frame, 0.0, outcome);
            if sub_frame.partial_cmp(&0.0) != Some(std::cmp::Ordering::Less) {
                next.sub_pose.mark_controller_nonnegative_applied();
            }
            apply_clone_sample(next, true).map_err(|reason| self.clone_gap(id, reason))?;
            next.sub_overlay = next
                .pose
                .overlay(&next.sub_pose, (next.root_track, next.root_rotation_track))?;
            if main.is_none() {
                next.pose.record(address, sub_frame, 0.0, outcome);
            }
        } else {
            next.sub_overlay = Overlay::default();
        }
        next.sub_frame = if sub.is_some() { sub_frame } else { 0.0 };
        next.switches = source.switches;
        next.blends = source.blends;
        next.clear_motion_proxy();
        Ok(())
    }

    fn check_clone_sample(&self, id: ActorId, outcome: PoseOutcome) -> io::Result<()> {
        if let Some(gap) = outcome.unsupported_channel {
            return Err(UnsupportedBehavior::new(
                gap.finding,
                format!(
                    "clone slot {} channel {} on track {}",
                    id.index, gap.channel, gap.track
                ),
                self.accuracy_tick,
            )
            .into_error());
        }
        if outcome.confirmed_cuts != 0 {
            return Err(UnsupportedBehavior::new(
                "AM10",
                format!("clone slot {} unsupported complement", id.index),
                self.accuracy_tick,
            )
            .into_error());
        }
        Ok(())
    }
}

fn clear_controller(state: &mut ModelColourState, sub: bool) {
    if sub {
        state.sub_targets = None;
        state.sub_tracks = None;
        state.sub_entries = None;
        state.sub_flags = None;
    } else {
        state.main_targets = None;
        state.main_tracks = None;
        state.main_entries = None;
        state.main_flags = None;
    }
}

fn apply_clone_sample(next: &mut ActorAnimation, sub: bool) -> io::Result<()> {
    let pose = if sub { &next.sub_pose } else { &next.main_pose };
    let roots = if sub {
        (None, None)
    } else {
        (next.root_track, next.root_rotation_track)
    };
    if let Some(state) = &mut next.colours {
        state.apply_sample(pose, sub).map_err(io::Error::other)?;
        if !next.applied.matches_model(state) {
            return Err(io::Error::other("clone hierarchy/model identity mismatch"));
        }
        let targets = if sub {
            state.sub_targets.as_deref()
        } else {
            state.main_targets.as_deref()
        }
        .ok_or_else(|| io::Error::other("clone application bindings unavailable"))?;
        next.applied
            .apply_pose_bound(pose, roots.0, roots.1, Some(targets));
        next.applied.apply_object_writes(pose, state, sub)?;
    } else {
        next.applied.apply_pose_except(pose, roots.0, roots.1);
    }

    AnimationDriver::apply_modifier_sample(&mut next.modifiers, pose, sub)?;
    AnimationDriver::apply_texture_modifier_sample(&mut next.texture_modifiers, pose, sub)?;
    AnimationDriver::apply_collision_sample(&mut next.collision_fields, pose, sub)?;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/animation_driver/clone_sampling/tests.rs"]
mod tests;
