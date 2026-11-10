//! Native Formation104 control, using the existing action, FAS and terrain owners.
use super::{
    EventAssets, World,
    battle_formation::{BattleFormationHost, BattleFormationRuntime},
};
use crate::{
    actors::ActorId,
    animation_driver::{ActorPose, PoseRequest},
    combat::{
        action::AttackRequest,
        effects::{EffectCommand, EffectDisposition, EffectOutput},
        formation::{FormationGeometry, dist_per_time},
        formation_actions::{
            FormationActionCommand, FormationActionHost, FormationActionReply, FormationEffectFacts,
        },
        formation_navigation::{
            FormationControlStage, FormationNavigation, FormationNavigationHost, NavigationCommand,
            NavigationReply, NavigatorActorFacts, NavigatorCollisionFacts, NavigatorExplosionFacts,
            NavigatorManagerFacts,
        },
        movement::MovementRequest,
    },
    interpreter::Interpreter,
    rng::EngineRandom,
};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn refuse(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

/// GetDistanceTo 3D3DB0..3D3DE0: `sub.s` own - point, `mul.s` z then x,
/// `add.s` x*x + z*z, `sqrt.s`.
fn wave_distance_to(own: [f32; 3], point: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    let dx = ee::sub(own[0], point[0]);
    let dz = ee::sub(own[2], point[2]);
    ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz)))
}

/// Wave _GetRegulationDirection 3CA470..3CA488: atan2f of the `sub.s` deltas
/// previous - own. There is no equal-position case: atan2f 11F0B8 answers
/// +0 for two +0 words.
fn wave_direction(previous: [f32; 3], own: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    super::fall_ground::atan2f(ee::sub(previous[0], own[0]), ee::sub(previous[2], own[2]))
}

struct BattleNavigationHost<'a> {
    base: BattleFormationHost<'a>,
    move_box: Option<[[f32; 4]; 4]>,
    /// Collision volumes for Wave's GetDistanceTo 3D3D60 (prepared only
    /// for a Wave navigator with geometry admitted).
    hit_geometry: Option<super::battle_geometry::BattleHitGeometry>,
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_formation_navigation.rs"]
mod tests;

impl FormationActionHost for BattleNavigationHost<'_> {
    fn actor(
        &self,
        actor: ActorId,
    ) -> io::Result<crate::combat::formation_actions::FormationActionFacts> {
        self.base.actor(actor)
    }
    fn effects(&self) -> &[FormationEffectFacts] {
        self.base.effects()
    }
    fn execute(&mut self, command: FormationActionCommand) -> io::Result<FormationActionReply> {
        self.base.execute(command)
    }
}

impl FormationNavigationHost for BattleNavigationHost<'_> {
    fn navigator_actor(&self, id: ActorId) -> io::Result<NavigatorActorFacts> {
        let world = &*self.base.world;
        let character = world
            .battle
            .character(id)
            .ok_or_else(|| invalid("navigator character is absent"))?;
        let plugin = world
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("navigator plugin is absent"))?;
        let actor = world
            .actors
            .get(id)
            .ok_or_else(|| invalid("navigator field actor is absent"))?;
        Ok(NavigatorActorFacts {
            position: character.position,
            yaw: character.yaw,
            radius: self.base.actor(id)?.actor.radius,
            status: character.action.public_status(),
            // The differ in world space, through the handler +0x90 (28AF38).
            displacement: actor
                .animation
                .world_root_delta_in_frame(&actor.world_matrix()),
            suitable_distance: plugin.movement.suitable_distance,
            speed_bonus: character.revisions.move_speed,
            // USA Pad IsHold reads the global held Circle bit; it is unrelated
            // to a character being grabbed. Base/ComThink IsHold is false.
            held: plugin.ids[0] == 0x101
                && world.battle.pad.connected
                && world.battle.pad.held & crate::pad::CIRCLE != 0,
            touching_wall: actor.collision_present && character.collision.attribute & 8 != 0,
            fall_state: actor.fall.as_ref().map_or(0, |fall| fall.section),
            target: character.target,
            chain: character.action.chain_step,
            combo_accept: character.action.combo_accept,
        })
    }

    fn manager(&self, leader: ActorId) -> io::Result<NavigatorManagerFacts> {
        let manager = self
            .base
            .world
            .battle
            .formations
            .managers
            .iter()
            .find(|manager| manager.leader.actor == leader)
            .ok_or_else(|| invalid("navigator formation manager is absent"))?;
        Ok(NavigatorManagerFacts {
            members: manager
                .members
                .map(|member| member.map(|member| member.actor)),
            surround_besiege: manager.surround_besiege,
            rush_active: manager.rush_active,
            ready: manager.actions.square.ready,
        })
    }

    fn regulation(&self, navigation: &FormationNavigation) -> io::Result<([f32; 3], f32)> {
        let mut manager = self
            .base
            .world
            .battle
            .formations
            .managers
            .iter()
            .find(|manager| manager.leader.actor == navigation.leader)
            .ok_or_else(|| invalid("navigator regulation manager is absent"))?
            .clone();
        // Wave's subclass selects its dynamic point after _Start, independently
        // of the outer formation manager's phase.
        if manager.id == 1 {
            manager.wave_moving = navigation.stage == FormationControlStage::Running;
        }
        let actors = self.base.world.battle_formation_actors()?;
        // Guard and Wide compute their points from factual actor position and
        // yaw; their source bodies do not query a MoveBox matrix.
        let matrix = if matches!(manager.id, 4 | 6) {
            [[0.0; 4]; 4]
        } else {
            self.move_box
                .ok_or_else(|| invalid("navigator regulation MoveBox was not admitted"))?
        };
        // Wave _GetRegulationPoint 3CA88C: GetDistanceTo 3D3D60 measures from
        // the own model position to the previous member's collision shortest
        // point (vt+40 on +A0, mask 0x20).
        let wave_distance = if manager.id == 1 && manager.wave_moving {
            let previous = (0..usize::from(navigation.slot))
                .rev()
                .find_map(|slot| manager.members[slot]);
            match (previous, self.hit_geometry.as_ref()) {
                (Some(previous), Some(hit)) => {
                    let own = self.navigator_actor(navigation.actor)?.position;
                    let point = hit.shortest(previous.actor, own, 0x20).point;
                    Some(wave_distance_to(own, point))
                }
                _ => None,
            }
        } else {
            None
        };
        let geometry = FormationGeometry {
            manager: &manager,
            actors: &actors,
            move_box: matrix,
            wave_distance,
        };
        let point = geometry.point(navigation.slot)?;
        let direction = if manager.id == 1 {
            let previous = (0..usize::from(navigation.slot))
                .rev()
                .find_map(|slot| manager.members[slot])
                .ok_or_else(|| invalid("Wave direction has no predecessor"))?;
            let own = self.navigator_actor(navigation.actor)?;
            let previous = self.navigator_actor(previous.actor)?;
            wave_direction(previous.position, own.position)
        } else {
            geometry.direction(navigation.slot)?
        };
        Ok((point, direction))
    }

    fn can_walk(&mut self, actor: ActorId, point: [f32; 3]) -> io::Result<bool> {
        self.base
            .world
            .battle_can_walk(self.base.assets, actor, point)
    }

    fn team_collisions(&self, actor: ActorId) -> io::Result<Vec<NavigatorCollisionFacts>> {
        let own = self
            .base
            .world
            .battle
            .character(actor)
            .ok_or_else(|| invalid("navigator team sieve owner is absent"))?;
        self.base
            .world
            .battle
            .characters
            .iter()
            .filter(|other| other.team == own.team && other.attach_status >= 4 && other.live())
            .map(|other| {
                Ok(NavigatorCollisionFacts {
                    actor: other.actor,
                    position: other.position,
                    radius: self.base.actor(other.actor)?.actor.radius,
                })
            })
            .collect()
    }

    fn normal_enemies(&self, actor: ActorId) -> io::Result<Vec<NavigatorCollisionFacts>> {
        let own = self
            .base
            .world
            .battle
            .character(actor)
            .ok_or_else(|| invalid("navigator enemy sieve owner is absent"))?;
        self.base
            .world
            .battle
            .characters
            .iter()
            .filter(|other| {
                other.actor != actor
                    && other.attach_status >= 4
                    && other.live()
                    && other.action.grab.is_none()
                    && other.targetable()
                    && (own.team == 15 || other.team != own.team)
            })
            .map(|other| {
                Ok(NavigatorCollisionFacts {
                    actor: other.actor,
                    position: other.position,
                    radius: self.base.actor(other.actor)?.actor.radius,
                })
            })
            .collect()
    }

    fn first_formation_attack(&mut self, actor: ActorId) -> io::Result<Option<i16>> {
        match self
            .base
            .execute(FormationActionCommand::SelectFormationAttack { actor })?
        {
            FormationActionReply::Int(value) => {
                Ok(Some(i16::try_from(value).map_err(|_| {
                    invalid("formation attack selector exceeds native short")
                })?))
            }
            FormationActionReply::None => Ok(None),
            _ => Err(invalid(
                "formation attack selector returned an invalid reply",
            )),
        }
    }

    fn explosion(&self, effect: ActorId) -> io::Result<NavigatorExplosionFacts> {
        let character = self
            .base
            .world
            .battle
            .character(effect)
            .ok_or_else(|| invalid("navigator effect character is absent"))?;
        Ok(NavigatorExplosionFacts {
            contacts: character
                .attack_hit_times
                .wrapping_add(character.attack_guard_times),
            point: character.last_intersected_point,
            damage: character.last_attack_damage as i32,
        })
    }

    fn execute_navigation(&mut self, command: NavigationCommand) -> io::Result<NavigationReply> {
        use NavigationCommand as C;
        let world = &mut *self.base.world;
        let assets = &mut *self.base.assets;
        let runtime = &mut self.base.runtime;
        match command {
            C::Target { actor, target } => {
                world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("navigator target owner is absent"))?
                    .target = target
            }
            C::MovePoint {
                actor,
                point,
                mode,
                magnitude,
                flags,
            } => world.battle_start_movement(
                actor,
                MovementRequest::Point {
                    point,
                    mode,
                    magnitude,
                    flags,
                    angle_offset: 0.0,
                },
            )?,
            C::MoveCharacter {
                actor,
                target,
                mode,
                magnitude,
                flags,
            } => world.battle_start_movement(
                actor,
                MovementRequest::Character {
                    target,
                    mode,
                    magnitude,
                    flags,
                    angle_offset: 0.0,
                },
            )?,
            C::SuitableDistance { actor, distance } => world
                .battle
                .plugins
                .get_mut(&actor)
                .ok_or_else(|| invalid("navigator movement owner is absent"))?
                .movement
                .set_suitable_distance(distance)?,
            C::ProhibitGuard { actor, value } => {
                world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("navigator action owner is absent"))?
                    .action
                    .prohibit_guard = value
            }
            C::Guard { actor } => refuse(world.dispatch_battle_action(
                assets,
                actor,
                runtime.random(),
                |character, catalog, _| {
                    character
                        .action
                        .do_guard(false, character.action_parameters(), catalog)
                },
            ))?,
            C::Backstep { actor } => refuse(world.dispatch_battle_action(
                assets,
                actor,
                runtime.random(),
                |character, catalog, _| {
                    character.action.do_backstep(
                        character.target,
                        character.action_parameters(),
                        catalog,
                    )
                },
            ))?,
            C::GetUp { actor } => refuse(world.dispatch_battle_action(
                assets,
                actor,
                runtime.random(),
                |character, catalog, _| {
                    character
                        .action
                        .do_get_up(character.action_parameters(), catalog)
                },
            ))?,
            C::RotateCharacter { actor, target } => {
                world.battle_rotate_to_character(actor, target, 0.0)?
            }
            C::Ready {
                leader,
                slot,
                value,
            } => {
                let manager = world
                    .battle
                    .formations
                    .managers
                    .iter_mut()
                    .find(|manager| manager.leader.actor == leader)
                    .ok_or_else(|| invalid("navigator readiness manager is absent"))?;
                if manager.id == 5 {
                    manager.circle_ready[usize::from(slot)] = value;
                } else if manager.id == 9 {
                    manager.actions.mark_square_ready(slot, value)?;
                }
            }
            C::StandPoint {
                leader,
                slot,
                point,
            } => world.battle_set_formation_cannot_move_point(leader, slot, point)?,
            C::SummonFinished { leader } => world
                .battle
                .formations
                .managers
                .iter_mut()
                .find(|manager| manager.leader.actor == leader)
                .ok_or_else(|| invalid("navigator summon manager is absent"))?
                .summon_finished()?,
            C::Leave { actor, leader } => {
                world.battle_navigation_leave(assets, actor, leader, runtime.random())?
            }
            C::EffectCreate { kind, actor, other } => {
                return Ok(NavigationReply::Effect(
                    world.battle_navigator_effect_create_with_scripts(
                        assets,
                        runtime.interpreter(),
                        kind,
                        actor,
                        other,
                    )?,
                ));
            }
            C::EffectDelete { effect } => world.battle_navigator_effect_delete_with_scripts(
                assets,
                runtime.interpreter(),
                effect,
            )?,
            C::SweatPulse { actor } => world.battle_navigator_sweat_pulse(actor)?,
            C::Jump { actor, yaw } => {
                world.battle_damage_motion_only(
                    assets,
                    actor,
                    30.0,
                    f32::from_bits(0xbeb2_b8c2),
                    yaw,
                    1,
                    false,
                    runtime.random(),
                )?;
            }
            C::TorpedoCreate { actor } => {
                return Ok(NavigationReply::Actor(
                    world.battle_make_tactics_effect_with_scripts(
                        assets,
                        runtime.interpreter(),
                        actor,
                        5,
                        0x1028,
                        4,
                    )?,
                ));
            }
            C::TorpedoDelete { effect } => match runtime {
                BattleFormationRuntime::Full(interpreter) => {
                    world.battle_delete_character(assets, Some(interpreter), effect, false)?
                }
                BattleFormationRuntime::Random(random) => world
                    .battle_delete_character_with_random(
                        assets,
                        None,
                        effect,
                        false,
                        Some(random),
                    )?,
            },
            C::ExplosionCreate { actor, point } => {
                let effect = world.battle_make_tactics_effect_with_scripts(
                    assets,
                    runtime.interpreter(),
                    actor,
                    5,
                    0xfd2,
                    1,
                )?;
                if let Some(effect) = effect {
                    // MakeExplode3C7B5C..6C calls Param vt13C, i.e.
                    // SetAttackParamID3AD1B0. APT5 parameter0 only detects
                    // contact; parameter1 is the damaging explosion.
                    world.battle_set_attack_parameter(effect, 1)?;
                    if let Some(point) = point {
                        world
                            .battle
                            .character_mut(effect)
                            .ok_or_else(|| invalid("new Kamikaze explosion character is absent"))?
                            .position = point;
                        world
                            .actors
                            .get_mut(effect)
                            .ok_or_else(|| invalid("new Kamikaze explosion actor is absent"))?
                            .set_local_position(crate::placement::Vector3::new(
                                point[0], point[1], point[2],
                            ));
                    }
                }
                return Ok(NavigationReply::Actor(effect));
            }
            C::ClearExplosionDamage { effect } => {
                world
                    .battle
                    .character_mut(effect)
                    .ok_or_else(|| invalid("navigator explosion damage owner is absent"))?
                    .last_attack_damage = u32::MAX
            }
            C::SpoilHp { actor, amount } => {
                world.battle_apply_effect_output_with_random(
                    EffectOutput {
                        commands: vec![EffectCommand::SpoilHp { actor, amount }],
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                    },
                    Some(runtime.random()),
                )?;
                world.battle_flush_effects_runtime(assets, runtime)?;
            }
        }
        Ok(NavigationReply::None)
    }
}

impl World {
    /// GetDifference/GetMaxFrame of the current active MoveBox position
    /// controller (USA3CC5E0), using the retained KODS owner at both endpoints.
    fn battle_navigation_dist_per_time(
        &self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<f32> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| invalid("navigator motion actor is absent"))?;
        let Some(address) = actor.animation.clip else {
            return dist_per_time(None);
        };
        let Some(source) =
            actor.animation.loaded_sources[usize::from(actor.animation.motion_active_slot)].clone()
        else {
            return Err(invalid(
                "navigator current motion lacks its retained source",
            ));
        };
        let facts = assets
            .retained_clip_facts(address, source.clone(), 0.0, false)?
            .ok_or_else(|| invalid("navigator current retained clip is absent"))?;
        if facts.root_track.is_none() {
            return dist_per_time(None);
        }
        let mut endpoints = [[0.0; 3]; 2];
        for (index, frame) in [0.0, facts.clip.length].into_iter().enumerate() {
            let mut pose = ActorPose::default();
            pose.prepare(facts.tracks)?;
            let outcome = assets.sample_retained_pose(
                PoseRequest {
                    clip: address,
                    model_selector: actor.modelling_selector,
                    frame,
                    blend: 0.0,
                    snapshot: None,
                    include_script_only: false,
                    second_controller: false,
                    root_only_entries: None,
                    link_context: None,
                },
                source.clone(),
                &mut pose,
            )?;
            if outcome.is_none() {
                return Err(invalid("navigator MoveBox endpoint sample is absent"));
            }
            let position = (0..pose.len())
                .find(|track| pose.name(*track) == Some(b"MoveBox".as_slice()))
                .and_then(|track| pose.row(track))
                .and_then(|row| row.position);
            let Some(position) = position else {
                return dist_per_time(None);
            };
            endpoints[index] = position;
        }
        dist_per_time(Some((
            std::array::from_fn(|axis| endpoints[1][axis] - endpoints[0][axis]),
            facts.clip.length,
        )))
    }

    fn with_battle_navigation(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        runtime: BattleFormationRuntime<'_>,
        geometry: bool,
        operation: impl FnOnce(
            &mut FormationNavigation,
            &mut BattleNavigationHost<'_>,
        ) -> io::Result<()>,
    ) -> io::Result<()> {
        let navigation = self
            .battle
            .progression
            .navigators
            .get(&id)
            .ok_or_else(|| invalid("formation control navigator is absent"))?;
        let matrix = if geometry && !matches!(navigation.formation_id, 4 | 6) {
            Some(self.battle_move_box_matrix(assets, navigation.leader)?)
        } else {
            None
        };
        let mut navigation = self
            .battle
            .progression
            .navigators
            .remove(&id)
            .ok_or_else(|| invalid("formation navigator was removed during geometry admission"))?;
        navigation.pause_mask = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.control_halt_masks.get(&0x104))
            .copied()
            .unwrap_or(0);
        let hit_geometry = if geometry && navigation.formation_id == 1 {
            Some(self.battle_prepare_hit_geometry(assets)?)
        } else {
            None
        };
        let base = match runtime {
            BattleFormationRuntime::Full(interpreter) => {
                BattleFormationHost::new_for_actor_with_scripts(self, assets, interpreter, id)
            }
            BattleFormationRuntime::Random(random) => {
                BattleFormationHost::new_for_actor(self, assets, random, id)
            }
        };
        let mut host = BattleNavigationHost {
            base,
            move_box: matrix,
            hit_geometry,
        };
        let result = operation(&mut navigation, &mut host);
        if host.base.world.battle.character(id).is_some() && !navigation.removed {
            host.base
                .world
                .battle
                .progression
                .navigators
                .insert(id, navigation);
        }
        result
    }

    pub(super) fn battle_navigation_initialize(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let rate = self.battle_navigation_dist_per_time(assets, id)?;
        self.with_battle_navigation(
            assets,
            id,
            BattleFormationRuntime::Random(random),
            false,
            |navigation, host| navigation.initialize(host, rate),
        )
    }

    pub(super) fn battle_navigation_run_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.with_battle_navigation(
            assets,
            id,
            BattleFormationRuntime::Full(interpreter),
            true,
            |navigation, host| navigation.tick(host, sync),
        )
    }

    pub(super) fn battle_navigation_delete(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if !self.battle.progression.navigators.contains_key(&id) {
            return Ok(());
        }
        self.with_battle_navigation(
            assets,
            id,
            BattleFormationRuntime::Random(random),
            false,
            |navigation, host| {
                navigation.delete(host)?;
                navigation.removed = true;
                Ok(())
            },
        )
    }

    pub(super) fn battle_navigation_delete_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        if !self.battle.progression.navigators.contains_key(&id) {
            return Ok(());
        }
        self.with_battle_navigation(
            assets,
            id,
            BattleFormationRuntime::Full(interpreter),
            false,
            |navigation, host| {
                navigation.delete(host)?;
                navigation.removed = true;
                Ok(())
            },
        )
    }

    fn battle_navigation_leave(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        leader: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        // The owning manager performs member effects and restores the cached
        // control; use its existing DeleteMember path, including its outputs.
        self.battle_leave_formation(assets, id, leader, random)
    }

    pub(super) fn battle_navigation_combo_branch(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        if !self.battle.progression.navigators.contains_key(&id) {
            return Ok(false);
        }
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[0] != 0x104)
        {
            return Ok(false);
        }
        let mut allowed = false;
        self.with_battle_navigation(
            assets,
            id,
            BattleFormationRuntime::Random(random),
            false,
            |navigation, host| {
                allowed = navigation.combo_branch_allowed(host)?;
                Ok(())
            },
        )?;
        if !allowed {
            return Ok(false);
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("navigator combo actor is absent"))?;
        let next = character.action.next_attack_id();
        if next == 0xff {
            return Ok(false);
        }
        let target = character.target;
        if let Some(target) = target {
            let target = self
                .battle
                .character(target)
                .ok_or_else(|| invalid("navigator combo target is absent"))?;
            let motion = 25u8
                .wrapping_add(next % 10)
                .wrapping_add((next / 10).wrapping_mul(50));
            let attack = self.battle_attack_for_motion(id, motion, -1)?;
            if matches!(attack.damage.attack_class, 0 | 1) {
                let own = self
                    .actors
                    .get(id)
                    .and_then(|actor| actor.camera_walk)
                    .map_or(0.0, |walk| walk.radius);
                let other = self
                    .actors
                    .get(target.actor)
                    .and_then(|actor| actor.camera_walk)
                    .map_or(0.0, |walk| walk.radius);
                // ComboBranchCallback 3CBBB8..3CBC14: extent + (reach + stop)
                // (`add.s`), VU0 length own - target minus both radii
                // (`sub.s`), refused on `c.lt.s` limit < distance.
                use crate::fall_control::ee;
                // 3CBBCC..3CBBF0: VU0 `vsub`, `vmul`, `vadday`/`vmaddz`,
                // VSQRT, `vaddq.x` 0 + Q.
                let length = crate::vu0::add(
                    0.0,
                    crate::vu0::distance(character.position, target.position),
                );
                let distance = ee::sub(ee::sub(length, own), other);
                let extent = self
                    .battle
                    .parameters
                    .get(&id)
                    .map_or(0.0, |parameters| parameters.weapon_reach);
                if ee::lt(
                    ee::add(extent, ee::add(attack.reach, attack.stop_range)),
                    distance,
                ) {
                    return Ok(false);
                }
            }
        }
        refuse(
            self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
                character.action.do_attack(
                    AttackRequest::NextCombo,
                    character.target,
                    character.action_parameters(),
                    catalog,
                )
            }),
        )?;
        Ok(true)
    }
}
