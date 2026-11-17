//! Parameter-plugin ailment controls and their existing engine owners.
use super::*;
use crate::combat::{
    ailments::{AilmentControl, AilmentObservation, AilmentOp},
    effects::ailment_permissions,
    runtime::BattlePhase,
};
use crate::interpreter::Interpreter;
use crate::rng::EngineRandom;

impl World {
    pub(crate) fn battle_ailment_effective(&self, actor: ActorId) -> bool {
        self.battle
            .ailments
            .get(&actor)
            .is_some_and(AilmentControl::effective)
    }

    pub(crate) fn battle_initialize_ailment_control(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        ailment: u8,
        carried_from_field: bool,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if self
            .battle
            .character(actor)
            .is_some_and(|character| !character.hp_writable)
        {
            // The base and shot parameters ignore an ailment request. An
            // inactive Standard control belongs to its cached parameter, not
            // this call.
            return Ok(());
        }
        self.battle_delete_ailment_control(assets, actor)?;
        if ailment == 0 || self.battle.character(actor).is_none() {
            return Ok(());
        }
        let mut control = AilmentControl::new(ailment, carried_from_field)?;
        control.model_generation = self
            .actors
            .get(actor)
            .map_or(0, |actor| actor.collision_generation);
        let incarnation = self.battle_next_ailment_incarnation()?;
        control.incarnation = incarnation;
        let ops = control.initialize();
        self.battle.ailments.insert(actor, control);
        if let Some(character) = self.battle.character_mut(actor) {
            character.ailment_elapsed = 0.0;
        }
        if self.battle_apply_live_ailment_ops(
            assets,
            actor,
            incarnation,
            ops,
            None,
            Some(random),
        )? && !carried_from_field
            && ailment != 10
            && ailment_permissions(ailment)?.speak
        {
            self.battle_request_conversation_with_random(
                assets,
                actor,
                100 + u16::from(ailment),
                random,
            )?;
        }
        Ok(())
    }

    pub(crate) fn battle_set_ailment_neglect(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        value: bool,
    ) -> io::Result<()> {
        let Some(control) = self.battle.ailments.get_mut(&actor) else {
            return Ok(());
        };
        let incarnation = control.incarnation;
        let ops = control.set_neglect(value);
        self.battle_apply_live_ailment_ops(assets, actor, incarnation, ops, None, None)?;
        Ok(())
    }

    pub(crate) fn battle_delete_ailment_control(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
    ) -> io::Result<()> {
        let Some(mut control) = self.battle.ailments.remove(&actor) else {
            return Ok(());
        };
        // With no control the ailment counts as long past.
        if let Some(character) = self
            .battle
            .character_mut(actor)
            .filter(|character| character.hp_writable)
        {
            character.ailment_elapsed = f32::MAX;
        }
        let ops = control.delete(true);
        if control.ailment == 8 {
            self.battle_myopia_clear(actor);
        }
        self.battle_apply_ailment_ops(assets, actor, &mut control, ops, None, None)
    }

    pub(crate) fn battle_ailment_run(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        actor: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        let Some(control) = self.battle.ailments.get(&actor) else {
            return Ok(());
        };
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid ailment Run sync",
            ));
        }
        let incarnation = control.incarnation;
        let ailment = control.ailment;
        let observation = self.battle_ailment_observation(actor, control);
        let ops = self
            .battle
            .ailments
            .get_mut(&actor)
            .ok_or_else(|| io::Error::other("ailment onset control absent"))?
            .run_onset(observation);
        if !self.battle_apply_live_ailment_ops(
            assets,
            actor,
            incarnation,
            ops,
            Some(interpreter),
            None,
        )? {
            return Ok(());
        }
        // Every synchronous callback sees the actual controller. Replacing it
        // (including cure + the same ailment) retires this Run's saved pointer.
        if self
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.phase() == BattlePhase::BattleLoop)
            && self.battle_ailment_effective(actor)
        {
            if ailment == 4 {
                let mut next = crate::camera_runtime::r5900::sub(
                    self.battle
                        .ailments
                        .get(&actor)
                        .ok_or_else(|| io::Error::other("fire control absent"))?
                        .fire_jump_timer,
                    sync,
                );
                let status = self
                    .battle
                    .character(actor)
                    .ok_or_else(|| io::Error::other("fire owner absent"))?
                    .action
                    .public_status();
                if next <= 0.0
                    && (1..=4).contains(&status)
                    && self.battle_fire_jump_runtime(
                        assets,
                        actor,
                        &mut super::battle_formation::BattleFormationRuntime::Full(interpreter),
                    )?
                {
                    next = 180.0;
                }
                let Some(control) = self
                    .battle
                    .ailments
                    .get_mut(&actor)
                    .filter(|control| control.incarnation == incarnation)
                else {
                    return Ok(());
                };
                control.fire_jump_timer = next;
                let next = crate::camera_runtime::r5900::sub(control.fire_timer, sync);
                let next = if next <= 0.0 {
                    let hp_max = self
                        .battle
                        .character(actor)
                        .ok_or_else(|| io::Error::other("fire owner absent"))?
                        .hp_max;
                    if self.battle_spoil_hp_with_scripts(
                        assets,
                        actor,
                        crate::combat::ailments::fire_damage(hp_max)?,
                        interpreter,
                    )? {
                        return Ok(());
                    }
                    60.0
                } else {
                    next
                };
                let Some(control) = self
                    .battle
                    .ailments
                    .get_mut(&actor)
                    .filter(|control| control.incarnation == incarnation)
                else {
                    return Ok(());
                };
                control.fire_timer = next;
            } else if ailment == 6 {
                let next = crate::camera_runtime::r5900::sub(
                    self.battle
                        .ailments
                        .get(&actor)
                        .ok_or_else(|| io::Error::other("poison control absent"))?
                        .poison_timer,
                    sync,
                );
                let next = if next <= 0.0 {
                    let level = self
                        .battle
                        .parameters
                        .get(&actor)
                        .ok_or_else(|| io::Error::other("poison Standard status absent"))?
                        .level();
                    // The poison control reads the poison damage only when
                    // timer - sync is at or below 0: the level is read first,
                    // then exactly one Random(3), and the amount is
                    // (int)(level / 5.0 + roll + 0.99).
                    let amount = crate::combat::ailments::poison_damage(
                        u32::from(level),
                        interpreter.random.draw_modulo(3),
                    )?;
                    if self.battle_spoil_hp_with_scripts(assets, actor, amount, interpreter)? {
                        return Ok(());
                    }
                    180.0
                } else {
                    next
                };
                let Some(control) = self
                    .battle
                    .ailments
                    .get_mut(&actor)
                    .filter(|control| control.incarnation == incarnation)
                else {
                    return Ok(());
                };
                control.poison_timer = next;
            }
        }
        let Some(control) = self
            .battle
            .ailments
            .get(&actor)
            .filter(|control| control.incarnation == incarnation)
        else {
            return Ok(());
        };
        let observation = self.battle_ailment_observation(actor, control);
        let ops = self
            .battle
            .ailments
            .get_mut(&actor)
            .ok_or_else(|| io::Error::other("ailment model-change control absent"))?
            .run_model_change(observation);
        if !self.battle_apply_live_ailment_ops(
            assets,
            actor,
            incarnation,
            ops,
            Some(interpreter),
            None,
        )? {
            return Ok(());
        }
        let loop_running = self
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.phase() == BattlePhase::BattleLoop);
        if let Some(control) = self
            .battle
            .ailments
            .get_mut(&actor)
            .filter(|control| control.incarnation == incarnation)
        {
            control.advance_elapsed(sync, loop_running)?;
            let elapsed = control.elapsed;
            if let Some(character) = self.battle.character_mut(actor) {
                character.ailment_elapsed = elapsed;
            }
        }
        Ok(())
    }

    fn battle_next_ailment_incarnation(&mut self) -> io::Result<u64> {
        let next = self
            .battle
            .ailment_incarnation
            .checked_add(1)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ailment controller identity exhausted",
                )
            })?;
        self.battle.ailment_incarnation = next;
        Ok(next)
    }

    /// The map retains the live owner across every script callback. Only
    /// fields written by the visual operation are merged afterward; a recursive
    /// neglect/Run write is not overwritten by a stale whole-controller clone.
    fn battle_apply_live_ailment_ops(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        incarnation: u64,
        ops: Vec<AilmentOp>,
        mut interpreter: Option<&mut Interpreter>,
        mut random: Option<&mut EngineRandom>,
    ) -> io::Result<bool> {
        for op in ops {
            let Some(mut control) = self
                .battle
                .ailments
                .get(&actor)
                .filter(|control| control.incarnation == incarnation)
                .cloned()
            else {
                return Ok(false);
            };
            let previous_effect = control.effect;
            let previous_face = control.snow_face_pending;
            let releasing = matches!(op, AilmentOp::ReleaseEffect { .. });
            if releasing {
                // Release relinquishes the controller link before running the
                // visual's authored cleanup, preventing recursive double-delete.
                self.battle
                    .ailments
                    .get_mut(&actor)
                    .ok_or_else(|| io::Error::other("ailment visual release owner absent"))?
                    .effect = None;
            }
            let result = self.battle_apply_ailment_ops(
                assets,
                actor,
                &mut control,
                vec![op],
                interpreter.as_deref_mut(),
                random.as_deref_mut(),
            );
            let current = self
                .battle
                .ailments
                .get_mut(&actor)
                .filter(|current| current.incarnation == incarnation);
            if let Some(current) = current {
                if control.effect != previous_effect
                    && current.effect == if releasing { None } else { previous_effect }
                {
                    current.effect = control.effect;
                }
                if control.snow_face_pending != previous_face
                    && current.snow_face_pending == previous_face
                {
                    current.snow_face_pending = control.snow_face_pending;
                }
            }
            result?;
        }
        Ok(self
            .battle
            .ailments
            .get(&actor)
            .is_some_and(|control| control.incarnation == incarnation))
    }

    fn battle_ailment_observation(
        &self,
        actor: ActorId,
        control: &AilmentControl,
    ) -> AilmentObservation {
        let source = self.actors.get(actor);
        let effect = control.effect.and_then(|id| self.actors.get(id));
        let effect_motion = effect
            .and_then(|actor| actor.anim.running())
            .map_or(0, |request| request.index & 0x00ff_ffff);
        AilmentObservation {
            effect_motion,
            effect_motion_busy: effect
                .is_some_and(|actor| actor.anim.parked() != 0 || actor.anim.running().is_some()),
            controlled_hero: self
                .battle
                .character(actor)
                .is_some_and(|character| character.controlled_hero),
            owner_attached: self
                .battle
                .character(actor)
                .is_some_and(|character| character.attach_status == 4),
            owner_model_generation: source.map_or(0, |actor| actor.collision_generation),
            owner_tiny: source
                .and_then(|actor| actor.attributes)
                .is_some_and(|attr| attr.effect_root_sync),
        }
    }

    fn battle_apply_ailment_ops(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        control: &mut AilmentControl,
        ops: Vec<AilmentOp>,
        mut interpreter: Option<&mut Interpreter>,
        mut random: Option<&mut EngineRandom>,
    ) -> io::Result<()> {
        for op in ops {
            match op {
                AilmentOp::Sound(se) => self.battle_play_se(
                    actor,
                    0,
                    se,
                    0x8000_0000,
                    audio::SeParams {
                        p5: 0,
                        p6: 127,
                        p7: 64,
                        p8: 0,
                    },
                )?,
                AilmentOp::Palette {
                    index,
                    value,
                    immediate,
                } => {
                    // Palette morph with children (0, index, 0|30, current,
                    // value, null). A model whose texture modifiers own its
                    // palettes takes the same per-node rates as a script's
                    // unnamed palette play.
                    let duration = if immediate { 0.0 } else { 30.0 };
                    let mut owned = Vec::new();
                    for id in self.battle_ailment_children(actor) {
                        crate::animation_driver::AnimationDriver::prepare_colour_model(
                            &mut self.actors,
                            assets,
                            id,
                        )?;
                        let Some(child) = self.actors.get_mut(id) else {
                            continue;
                        };
                        if child.animation.texture_modifiers.installed() {
                            owned.push(id);
                        } else {
                            child
                                .auto_rate
                                .play_palette_morph(0, index, duration, None, value);
                        }
                    }
                    self.play_palette_morph_targets(
                        assets,
                        &owned,
                        &crate::commands::actor_semantics::NodeName::None,
                        0,
                        index,
                        duration,
                        None,
                        value,
                    )?;
                }
                AilmentOp::OwnerFreeze {
                    enabled,
                    exclude_particles,
                } => self.battle_ailment_owner_freeze_with_scripts(
                    assets,
                    actor,
                    enabled,
                    exclude_particles,
                    interpreter.as_deref_mut(),
                )?,
                AilmentOp::Persistence(enabled) => {
                    self.battle_ailment_persistence(assets, actor, enabled)?
                }
                AilmentOp::CollisionEnabled(enabled) => {
                    if let Some(actor) = self
                        .actors
                        .get_mut(actor)
                        .filter(|actor| actor.collision_present)
                    {
                        actor.floor.attribute = (actor.floor.attribute & !1) | u32::from(enabled);
                    }
                }
                AilmentOp::AbortBattleEffects => {
                    let attached = self
                        .battle
                        .character(actor)
                        .is_some_and(|character| character.attach_status >= 4);
                    // Party membership is asked of the party itself; owning a
                    // persistent person record does not imply party membership.
                    let party_member = self.battle.character(actor).is_some_and(|character| {
                        self.session_seed.as_ref().is_some_and(|seed| {
                            seed.state
                                .config
                                .party()
                                .contains(&(character.order.character as u16))
                        })
                    });
                    let identity = self.battle_effect_identity(actor)?;
                    self.battle_stage_effect_revisions()?;
                    let output =
                        self.battle
                            .effects
                            .battle_finish(identity, party_member, attached);
                    self.battle_apply_effect_output(assets, &output)?;
                }
                AilmentOp::ClearTeamTactics => {
                    if let Some(character) = self
                        .battle
                        .character(actor)
                        .filter(|character| character.leader)
                    {
                        let team = character.team;
                        let actors = self
                            .battle
                            .characters
                            .iter()
                            .filter(|candidate| {
                                !candidate.effect
                                    && if team == 15 {
                                        candidate.actor == actor
                                    } else {
                                        candidate.team == team
                                    }
                            })
                            .map(|candidate| candidate.actor)
                            .collect::<Vec<_>>();
                        for id in actors {
                            self.battle_delete_tactics(id, -1)?;
                        }
                    }
                }
                AilmentOp::ConfuseTarget => {
                    if self
                        .battle
                        .plugins
                        .get(&actor)
                        .is_some_and(|plugin| plugin.ids[0] == 0x102)
                    {
                        let candidates = self
                            .battle
                            .characters
                            .iter()
                            .filter(|candidate| {
                                candidate.actor != actor && ailment_targetable(candidate)
                            })
                            .map(|candidate| candidate.actor)
                            .collect::<Vec<_>>();
                        let target = if candidates.is_empty() {
                            None
                        } else {
                            Some(
                                candidates[interpreter
                                    .as_deref_mut()
                                    .map(|interpreter| &mut interpreter.random)
                                    .or(random.as_deref_mut())
                                    .ok_or_else(|| {
                                        io::Error::other(
                                            "confusion target selection has no shared RNG",
                                        )
                                    })?
                                    .draw_modulo(candidates.len() as u32)
                                    as usize],
                            )
                        };
                        if let Some(character) = self.battle.character_mut(actor) {
                            character.target = target;
                        }
                    }
                }
                AilmentOp::RestoreConfusedTarget => self.battle_restore_confusion_target(actor),
                AilmentOp::Scale(_) if control.ailment == 3 => {
                    self.battle_ailment_class_visual(assets, actor, control, op)?
                }
                _ => {
                    if !self.battle_ailment_visual_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        actor,
                        control,
                        op,
                    )? {
                        self.battle_ailment_class_visual(assets, actor, control, op)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The children search recursion includes every attached child kind.
    pub(super) fn battle_ailment_children(&self, actor: ActorId) -> Vec<ActorId> {
        self.actors.descendants_native(actor)
    }

    fn battle_restore_confusion_target(&mut self, actor: ActorId) {
        let Some(character) = self.battle.character(actor) else {
            return;
        };
        let team = character.team;
        if team == 15
            || !character
                .target
                .and_then(|id| self.battle.character(id))
                .is_some_and(|target| target.team == team)
        {
            return;
        }
        let position = character.position;
        let target = if self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[0] == 0x102)
        {
            // Confusion's end: the same-team sieve (-2) inverted, the AI target
            // check (true), then the nearest by distance (the searcher's quick
            // sort on VU0 lengths origin - candidate; ties resolve as that sort
            // leaves them).
            use crate::fall_control::ee;
            let mut candidates: Vec<(ActorId, f32)> = self
                .battle
                .characters
                .iter()
                .filter(|candidate| candidate.team != team && ailment_targetable(candidate))
                .map(|candidate| {
                    let delta: [f32; 3] = std::array::from_fn(|axis| {
                        ee::sub(position[axis], candidate.position[axis])
                    });
                    (
                        candidate.actor,
                        crate::vu0::length([delta[0], delta[1], delta[2]]),
                    )
                })
                .collect();
            searcher_distance_sort(&mut candidates);
            candidates.first().map(|(actor, _)| *actor)
        } else {
            None
        };
        if let Some(character) = self.battle.character_mut(actor) {
            character.target = target;
        }
    }
}

/// The AI target check with `true`: attach status 4, targetable, not KO
/// (ailment 0x200), not sucking (the holder's own grab), and action status
/// not 10.
fn ailment_targetable(character: &crate::combat::character::BattleCharacter) -> bool {
    character.attach_status >= 4
        && character.targetable()
        && character.ailment != 10
        && character.action.grab.is_none()
        && character.action.public_status() != 10
}

/// The character searcher's quick sort for nearest-first: first element pivot,
/// two/three element networks, swaps only on a strict `c.lt.s`.
fn searcher_distance_sort(values: &mut [(ActorId, f32)]) {
    use crate::fall_control::ee;
    let pair = |values: &mut [(ActorId, f32)], a: usize, b: usize| {
        if ee::lt(values[b].1, values[a].1) {
            values.swap(a, b);
        }
    };
    match values.len() {
        0 | 1 => (),
        2 => pair(values, 0, 1),
        3 => {
            pair(values, 0, 1);
            pair(values, 0, 2);
            pair(values, 1, 2);
        }
        _ => {
            let mut partition = 0;
            for candidate in 1..values.len() {
                if ee::lt(values[candidate].1, values[0].1) {
                    partition += 1;
                    values.swap(partition, candidate);
                }
            }
            values.swap(0, partition);
            let (before, after) = values.split_at_mut(partition);
            searcher_distance_sort(before);
            searcher_distance_sort(&mut after[1..]);
        }
    }
}

#[cfg(test)]
mod searcher_sort_tests {
    use super::*;

    #[test]
    fn quicksort_pivot_partition_reorders_equal_nearest_distances() {
        // Pivot 5 moves B(1) then C(1) ahead, swaps the pivot with C, then the
        // two-element network keeps [C, B]: the nearest pick is C, not the
        // first-in-pool B.
        let id = |index| ActorId {
            index,
            generation: 1,
        };
        let mut values = vec![(id(0), 5.0), (id(1), 1.0), (id(2), 1.0), (id(3), 9.0)];
        searcher_distance_sort(&mut values);
        assert_eq!(values[0].0, id(2));
    }
}
