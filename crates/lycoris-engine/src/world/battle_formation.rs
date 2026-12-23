//! Live Link managers and synchronous formation commands.
use super::*;
use crate::{
    combat::{
        action::{ActionCatalog, ActionEffect, AttackRequest},
        character::BattleCharacter,
        effects::EffectRequest,
        formation::*,
        formation_actions::*,
        formation_navigation::FormationNavigation,
        movement::MovementRequest,
    },
    fall_control::{FallQueries, NativeQuad},
    interpreter::Interpreter,
    placement::{Posture, Vector3},
    rng::EngineRandom,
};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn native_result(result: io::Result<()>) -> io::Result<i32> {
    match result {
        Ok(()) => Ok(0),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(-1),
        Err(error) => Err(error),
    }
}

/// The formation pause task. Its timer is independent of motion and summon
/// completion; the constructor sets 75.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationPause {
    pub leader: ActorId,
    pub remaining: f32,
    map_halt: u8,
    #[serde_as(as = "[_; crate::actors::ACTOR_SLOTS]")]
    actor_halts: [u8; crate::actors::ACTOR_SLOTS],
    windows: Option<super::camp_window_status::CampWindowStatus>,
    restored: bool,
}
impl FormationPause {
    fn new(world: &mut World, leader: ActorId) -> io::Result<Self> {
        let map_halt = world.map.animation.halt_byte();
        let actor_halts = std::array::from_fn(|index| {
            world
                .actors
                .id_at_index(index)
                .and_then(|id| world.actors.get(id))
                .map_or(0, |actor| actor.halt_mask)
        });
        world.map.animation.set_halt(1, 1);
        world.set_all_character_halts(8, 8);
        let windows = Some(super::camp_window_status::CampWindowStatus::push(world)?);
        Ok(Self {
            leader,
            remaining: 75.0,
            map_halt,
            actor_halts,
            windows,
            restored: false,
        })
    }
    fn restore(&mut self, world: &mut World) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        world.map.animation.set_halt(self.map_halt, 0xff);
        world.restore_character_halts(self.actor_halts, 0xff);
        if let Some(windows) = self.windows.take() {
            windows.restore(world)?;
        }
        self.restored = true;
        Ok(())
    }
    pub fn retained_bytes(&self) -> usize {
        self.windows.as_ref().map_or(
            0,
            super::camp_window_status::CampWindowStatus::retained_bytes,
        )
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.leader.index));
        fold(self.leader.generation);
        fold(self.remaining.to_bits());
        fold(u32::from(self.map_halt));
        fold(u32::from(self.restored));
        for halt in self.actor_halts {
            fold(u32::from(halt));
        }
        fold(u32::from(self.windows.is_some()));
        if let Some(windows) = &self.windows {
            windows.fold_digest(fold);
        }
    }
}

pub(super) enum BattleFormationRuntime<'a> {
    Full(&'a mut Interpreter),
    Random(&'a mut EngineRandom),
}
impl BattleFormationRuntime<'_> {
    pub(super) fn random(&mut self) -> &mut EngineRandom {
        match self {
            Self::Full(interpreter) => &mut interpreter.random,
            Self::Random(random) => random,
        }
    }
    pub(super) fn interpreter(&mut self) -> Option<&mut Interpreter> {
        match self {
            Self::Full(interpreter) => Some(interpreter),
            Self::Random(_) => None,
        }
    }
    fn reborrow(&mut self) -> BattleFormationRuntime<'_> {
        match self {
            Self::Full(interpreter) => BattleFormationRuntime::Full(interpreter),
            Self::Random(random) => BattleFormationRuntime::Random(random),
        }
    }
}
pub(super) struct BattleFormationHost<'a> {
    pub(super) world: &'a mut World,
    pub(super) assets: &'a mut dyn EventAssets,
    pub(super) runtime: BattleFormationRuntime<'a>,
    pub(super) effects: Vec<FormationEffectFacts>,
    query_actor: Option<ActorId>,
}
impl<'a> BattleFormationHost<'a> {
    pub(super) fn new(
        world: &'a mut World,
        assets: &'a mut dyn EventAssets,
        random: &'a mut EngineRandom,
    ) -> Self {
        let effects = effect_facts(world);
        Self {
            world,
            assets,
            runtime: BattleFormationRuntime::Random(random),
            effects,
            query_actor: None,
        }
    }
    pub(super) fn new_for_actor(
        world: &'a mut World,
        assets: &'a mut dyn EventAssets,
        random: &'a mut EngineRandom,
        actor: ActorId,
    ) -> Self {
        let mut host = Self::new(world, assets, random);
        host.query_actor = Some(actor);
        host
    }
    pub(super) fn new_for_actor_with_scripts(
        world: &'a mut World,
        assets: &'a mut dyn EventAssets,
        interpreter: &'a mut Interpreter,
        actor: ActorId,
    ) -> Self {
        Self::with_runtime(
            world,
            assets,
            BattleFormationRuntime::Full(interpreter),
            Some(actor),
        )
    }
    fn with_runtime(
        world: &'a mut World,
        assets: &'a mut dyn EventAssets,
        runtime: BattleFormationRuntime<'a>,
        actor: Option<ActorId>,
    ) -> Self {
        let effects = effect_facts(world);
        Self {
            world,
            assets,
            runtime,
            effects,
            query_actor: actor,
        }
    }
    fn refresh_effects(&mut self) {
        self.effects = effect_facts(self.world);
    }
    fn query_actor(&self) -> io::Result<ActorId> {
        self.query_actor
            .ok_or_else(|| invalid("formation terrain query has no actor"))
    }
    fn dispatch_action(
        &mut self,
        actor: ActorId,
        operation: impl FnOnce(
            &mut BattleCharacter,
            &ActionCatalog,
            &mut EngineRandom,
        ) -> io::Result<Vec<ActionEffect>>,
    ) -> io::Result<()> {
        match &mut self.runtime {
            BattleFormationRuntime::Full(interpreter) => self
                .world
                .dispatch_battle_action_with_scripts(self.assets, actor, interpreter, operation),
            BattleFormationRuntime::Random(random) => {
                self.world
                    .dispatch_battle_action(self.assets, actor, random, operation)
            }
        }
    }
}
fn effect_facts(world: &World) -> Vec<FormationEffectFacts> {
    world
        .battle
        .characters
        .iter()
        .filter(|character| character.effect)
        .map(|character| FormationEffectFacts {
            actor: character.actor,
            owner: character.owner,
            position: character.position,
            attack_hits: character.attack_hit_times,
            attack_guards: character.attack_guard_times,
        })
        .collect()
}
impl FormationActionHost for BattleFormationHost<'_> {
    fn actor(&self, id: ActorId) -> io::Result<FormationActionFacts> {
        let character = self
            .world
            .battle
            .character(id)
            .ok_or_else(|| invalid("formation action actor absent"))?;
        let plugin = self
            .world
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("formation action plugin absent"))?;
        let field = self
            .world
            .actors
            .get(id)
            .ok_or_else(|| invalid("formation action field actor absent"))?;
        let posture = field.local_posture();
        Ok(FormationActionFacts {
            actor: self.world.battle_formation_actor(id)?,
            attack_refused: character.action.link_refusal != 0,
            can_first_attack: character
                .action
                .capabilities(character.action_parameters(), &plugin.catalog)
                .can_first_attack,
            can_rotate: character.action.can_rotate(),
            target: character.target,
            attack_hits: character.attack_hit_times,
            attack_guards: character.attack_guard_times,
            attack_parameter: plugin.attack_parameter,
            pad_controlled: character.controlled_hero,
            touching_wall: field.collision_present && character.collision.attribute & 8 != 0,
            posture: [posture.pitch, posture.yaw, posture.roll],
        })
    }
    fn effects(&self) -> &[FormationEffectFacts] {
        &self.effects
    }
    fn execute(&mut self, command: FormationActionCommand) -> io::Result<FormationActionReply> {
        use FormationActionCommand as C;
        use FormationActionReply as R;
        let reply = match command {
            C::FunctionHalt {
                actor,
                mask,
                signal,
            } => {
                match &mut self.runtime {
                    BattleFormationRuntime::Full(interpreter) => {
                        self.world.battle_function_halt_with_scripts(
                            self.assets,
                            actor,
                            mask,
                            signal,
                            Some(interpreter),
                            None,
                        )?
                    }
                    BattleFormationRuntime::Random(random) => {
                        self.world.battle_function_halt_with_scripts(
                            self.assets,
                            actor,
                            mask,
                            signal,
                            None,
                            Some(random),
                        )?
                    }
                }
                R::None
            }
            C::ProhibitAttack { actor, value } => {
                self.world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("formation attack prohibition actor absent"))?
                    .action
                    .prohibit_attack = value;
                R::None
            }
            C::MoveReflect { actor, value } => {
                self.world.battle_set_move_reflect(actor, value)?;
                R::None
            }
            C::SummonInvincible { actor, value } => {
                self.world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("summon invincibility actor absent"))?
                    .summon_invincible = value;
                R::None
            }
            C::CollisionAttribute { actor, mask, value } => {
                let character = self
                    .world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("formation collision actor absent"))?;
                character.collision.attribute =
                    (character.collision.attribute & !mask) | (value & mask);
                if let Some(field) = self.world.actors.get_mut(actor) {
                    field.floor.attribute = (field.floor.attribute & !mask) | (value & mask);
                }
                R::None
            }
            C::ClearFall { actor } => {
                crate::world::fall_control::clear_actor_fall(
                    self.world
                        .actors
                        .get_mut(actor)
                        .ok_or_else(|| invalid("formation fall actor absent"))?,
                );
                R::None
            }
            C::ClearAttackDisplacement { actor } => {
                self.world.battle_clear_attack_displacement(actor)?;
                R::None
            }
            C::SuckEnd { actor, damaged } => {
                self.world
                    .battle_suck_end(self.assets, actor, damaged, self.runtime.random())?;
                R::None
            }
            C::StopRotation { actor } => {
                self.world.battle_stop_rotation(actor)?;
                R::None
            }
            C::Idle { actor, force } => {
                native_result(self.dispatch_action(actor, |c, catalog, _| {
                    c.action.do_idle(force, c.action_parameters(), catalog)
                }))?;
                R::None
            }
            C::RotateTo { actor, yaw, force } => R::Int(native_result(
                self.world.battle_rotate_to_direction(actor, yaw, force),
            )?),
            C::SetPosition { actor, position } => {
                self.world.battle_set_character_position(actor, position)?;
                R::None
            }
            C::SetPosture { actor, posture } => {
                if posture.iter().any(|value| !value.is_finite()) {
                    return Err(invalid("nonfinite formation posture"));
                }
                let field = self
                    .world
                    .actors
                    .get_mut(actor)
                    .ok_or_else(|| invalid("formation posture actor absent"))?;
                let posture = Posture {
                    pitch: posture[0],
                    yaw: posture[1],
                    roll: posture[2],
                };
                field.set_local_posture(posture);
                field.rotate.set_chara_posture(posture);
                self.world
                    .battle
                    .character_mut(actor)
                    .ok_or_else(|| invalid("formation posture battle actor absent"))?
                    .yaw = posture.yaw;
                R::None
            }
            C::SetDiffer { actor, delta } => {
                if delta.iter().any(|value| !value.is_finite()) {
                    return Err(invalid("nonfinite formation movement difference"));
                }
                let field = self
                    .world
                    .actors
                    .get_mut(actor)
                    .ok_or_else(|| invalid("formation movement actor absent"))?;
                field.animation.root_delta = delta;
                field.animation.root_delta_world_space = false;
                field.animation.root_delta_native_frame = true;
                R::None
            }
            C::MoveToDirection {
                actor,
                direction,
                speed,
                yaw,
                flags,
            } => {
                self.world.battle_start_movement(
                    actor,
                    MovementRequest::Direction {
                        mode: direction,
                        magnitude: speed,
                        yaw,
                        flags,
                    },
                )?;
                R::None
            }
            C::MoveStop { actor } => {
                self.world.battle_stop_movement(actor)?;
                R::None
            }
            C::Forward {
                actor,
                direction,
                speed,
                reverse,
            } => R::Int(self.world.battle_formation_forward(
                self.assets,
                actor,
                direction,
                speed,
                reverse,
                self.runtime.random(),
            )?),
            C::Bend {
                actor,
                kind,
                first,
                second,
                third,
            } => {
                self.world.battle_bend(
                    self.assets,
                    actor,
                    kind,
                    first,
                    second,
                    third,
                    self.runtime.random(),
                )?;
                R::None
            }
            C::RushFlag { actor, value } => {
                self.world.battle_set_rush_flag(actor, value)?;
                R::None
            }
            C::Attack {
                actor,
                attack,
                target,
            } => {
                let request = if attack == -1 {
                    AttackRequest::NextCombo
                } else {
                    AttackRequest::Explicit {
                        id: u8::try_from(attack)
                            .map_err(|_| invalid("formation attack ID outside native byte"))?,
                        wide_member_zero: false,
                    }
                };
                R::Int(native_result(self.dispatch_action(
                    actor,
                    |c, catalog, _| {
                        c.action
                            .do_attack(request, target, c.action_parameters(), catalog)
                    },
                ))?)
            }
            C::MagicCharge {
                actor,
                kind,
                target,
            } => R::Int(native_result(self.dispatch_action(
                actor,
                |c, catalog, random| {
                    c.action
                        .do_magic_charge(kind, target, c.action_parameters(), catalog, random)
                },
            ))?),
            C::SelectFormationAttack { actor } => {
                match self
                    .world
                    .battle_select_formation_attack(actor, self.runtime.random())?
                {
                    Some(id) => R::Int(i32::from(id)),
                    None => R::None,
                }
            }
            C::TacticsEffect {
                owner,
                attack_type,
                character,
                sub_type,
            } => R::Actor(self.world.battle_make_tactics_effect_with_scripts(
                self.assets,
                self.runtime.interpreter(),
                owner,
                attack_type,
                character,
                sub_type,
            )?),
            C::Shockwave {
                leader,
                owner,
                radius,
                attack_type,
                sub_type,
            } => {
                let position = self
                    .world
                    .battle
                    .character(owner)
                    .ok_or_else(|| invalid("formation shockwave owner absent"))?
                    .position;
                R::Actor(self.world.battle_make_shockwave_with_scripts(
                    self.assets,
                    self.runtime.interpreter(),
                    leader,
                    owner,
                    position,
                    radius,
                    attack_type,
                    sub_type,
                )?)
            }
            C::TerrainHeight { position } => {
                let actor = self.query_actor()?;
                let mut ground =
                    super::fall_ground::PreparedFallGround::new(self.world, self.assets)?;
                let height = ground.height(NativeQuad::from_f32([
                    position[0],
                    position[1],
                    position[2],
                    1.0,
                ]))?;
                ground.commit(self.world, actor)?;
                R::Float(height)
            }
            C::NearestTerrainPoint { position } => {
                let actor = self.query_actor()?;
                R::Point(
                    self.world
                        .battle_nearest_landscape(self.assets, actor, position)?,
                )
            }
            C::CrossTerrainLine { from, to } => {
                let actor = self.query_actor()?;
                R::Point(
                    self.world
                        .battle_formation_cross_terrain(self.assets, actor, from, to)?,
                )
            }
            C::CameraFacts => {
                let target =
                    self.world
                        .camera_system
                        .capture_character
                        .and_then(|(character, instance)| {
                            self.world
                                .battle
                                .characters
                                .iter()
                                .find(|c| {
                                    c.order.character == u32::from(character)
                                        && c.order.instance == u32::from(instance)
                                })
                                .map(|c| c.actor)
                        });
                R::Camera(Some(FormationCameraFacts {
                    target,
                    coefficient: self.world.camera_system.system.target_coefficient(),
                }))
            }
            C::CameraCoefficient {
                coefficient,
                frames,
            } => {
                self.world
                    .camera_system
                    .system
                    .set_camera_target_coefficient(coefficient, frames);
                R::None
            }
            C::ReserveWaveSummon { actor } => {
                self.world.battle_reserve_wave_summon(actor)?;
                // The four manager slots contain their summon storage from
                // construction; this reservation has no further heap demand.
                R::Bool(true)
            }
            C::AllocateHermite => R::Controller(self.world.battle.progression.hermite.allocate()?),
            C::ConfigureHermite {
                controller,
                times,
                points,
            } => {
                self.world
                    .battle
                    .progression
                    .hermite
                    .configure(controller, times, points)?;
                R::None
            }
            C::SampleHermite { controller, time } => R::Vector(
                self.world
                    .battle
                    .progression
                    .hermite
                    .sample(controller, time)?,
            ),
            C::ReleaseHermite { controller } => {
                self.world.battle.progression.hermite.release(controller)?;
                R::None
            }
            command => self
                .world
                .battle_formation_action_presentation_with_scripts(
                    self.assets,
                    self.runtime.interpreter(),
                    &command,
                )?
                .ok_or_else(|| invalid("native formation visual command has no owner"))?,
        };
        self.refresh_effects();
        Ok(reply)
    }
}

impl World {
    pub(super) fn battle_set_rush_flag(&mut self, actor: ActorId, value: bool) -> io::Result<()> {
        self.battle
            .character_mut(actor)
            .ok_or_else(|| invalid("rush flag actor absent"))?
            .rushing = value;
        Ok(())
    }
    /// Clears the character's attack displacement X/Z only for action status 13/15.
    pub(super) fn battle_clear_attack_displacement(&mut self, actor: ActorId) -> io::Result<()> {
        let status = self
            .battle
            .character(actor)
            .ok_or_else(|| invalid("formation displacement actor absent"))?
            .action
            .public_status();
        if matches!(status, 13 | 15) {
            let field = self
                .actors
                .get_mut(actor)
                .ok_or_else(|| invalid("formation displacement field actor absent"))?;
            field.animation.root_delta[0] = 0.0;
            field.animation.root_delta[2] = 0.0;
        }
        Ok(())
    }
    /// The four source Wave slots already own their summon storage inside the
    /// bounded manager. Reserving a slot never increments the base start count.
    pub(super) fn battle_reserve_wave_summon(&mut self, actor: ActorId) -> io::Result<()> {
        if self.battle.character(actor).is_none() {
            return Err(invalid("Wave summon reservation actor absent"));
        }
        Ok(())
    }
    /// Chooses category 0 before 1 and consumes one random draw for the first
    /// nonempty category. No category returns attack 0.
    pub(super) fn battle_select_formation_attack(
        &self,
        actor: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<Option<i16>> {
        let plugin = self
            .battle
            .plugins
            .get(&actor)
            .ok_or_else(|| invalid("formation selector actor absent"))?;
        if plugin.ids[3] != 0x401 {
            return Ok(None);
        }
        let Some(select) = plugin.ai_aux.attack_select.as_ref() else {
            return Ok(None);
        };
        for category in 0..2 {
            let count = select.counts[category];
            if count != 0 {
                let index = random.draw_modulo(u32::from(count)) as usize;
                return select
                    .entries
                    .iter()
                    .filter(|entry| usize::from(entry.category) == category)
                    .nth(index)
                    .map(|entry| Some(entry.id))
                    .ok_or_else(|| {
                        invalid("formation selector category count disagrees with native entries")
                    });
            }
        }
        Ok(Some(0))
    }
    pub(super) fn battle_formation_cross_terrain(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<[f32; 3]>> {
        let mut ground = super::fall_ground::PreparedFallGround::new(self, assets)?;
        let lines = ground.battle_lines()?;
        let result =
            crate::combat::movement::find_cross_line_2d(from, to, &lines)?.map(|cross| cross.point);
        ground.commit(self, actor)?;
        Ok(result)
    }
    pub(super) fn battle_leave_formation(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        leader: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(index) = self
            .battle
            .formations
            .managers
            .iter()
            .position(|manager| manager.leader.actor == leader)
        else {
            return Ok(());
        };
        let mut manager = self.battle.formations.managers.remove(index);
        let result = (|| {
            let Some(slot) = manager
                .members
                .iter()
                .position(|member| member.is_some_and(|member| member.actor == actor))
            else {
                return Ok(());
            };
            let mut actions = std::mem::take(&mut manager.actions);
            // Deleting a member runs the link's own member-delete effect only
            // for a started manager; before that it clears the member flags
            // alone (delete_member).
            let result = if slot == 0 || !manager.started {
                Ok(())
            } else {
                actions.member_removed(
                    &mut manager,
                    slot as u8,
                    &mut BattleFormationHost::new_for_actor(self, assets, random, leader),
                )
            };
            manager.actions = actions;
            result?;
            let actors = self.battle_formation_actors()?;
            let snapshot = manager.clone();
            let output = manager.delete_member(actor, &actors)?;
            self.battle.formations.managers.insert(index, snapshot);
            let result = self.battle_apply_formation_output(assets, output, random);
            let live = self.battle_take_formation_snapshot(leader)?;
            manager.summon_count = live.summon_count;
            manager.circle_ready = live.circle_ready;
            manager.actions.square.ready = live.actions.square.ready;
            result
        })();
        self.battle.formations.managers.insert(index, manager);
        result
    }
    pub(super) fn battle_formation_actor(&self, id: ActorId) -> io::Result<FormationActor> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("formation member absent"))?;
        let field = self
            .actors
            .get(id)
            .ok_or_else(|| invalid("formation member has no field actor"))?;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("formation member has no plugin owner"))?;
        // The formation manager calls the selected parameter plugin's skill
        // getters. Base and Shot return zero, including a freshly created
        // actor awaiting its parameter plugin. Only Standard reads the
        // personal record's skill and level; enemies return zero.
        let (skill, skill_level) = match plugin.ids[3] {
            0x400 | 0x402 => (0, 0),
            0x401 => {
                let parameters = self
                    .battle
                    .parameters
                    .get(&id)
                    .ok_or_else(|| invalid("formation member has no parameter owner"))?;
                if parameters.is_enemy {
                    (0, 0)
                } else {
                    let skill = parameters
                        .life
                        .get(0x58)
                        .copied()
                        .ok_or_else(|| invalid("formation member life skill absent"))?;
                    let level = parameters
                        .life
                        .get(0x59)
                        .copied()
                        .ok_or_else(|| invalid("formation member skill level absent"))?;
                    (skill, level)
                }
            }
            _ => return Err(invalid("formation member has an unknown parameter plugin")),
        };
        let radius = self.battle_move_collision_radius(id)?;
        Ok(FormationActor {
            identity: super::battle_effects::effect_identity(character),
            team: character.team,
            // The character's live leader nibble changes with a leader change;
            // authored order flags describe only its initial value.
            rank: u8::from(character.leader),
            native_order: plugin.attached,
            party_index: character.party_slot.map_or(-1, i16::from),
            ailment: character.ailment,
            volty: self.battle_get_volty(id)?.value,
            action_status: character.action.public_status(),
            control_id: u32::from(plugin.ids[0]),
            previous_control: self
                .battle
                .progression
                .previous_controls
                .get(&id)
                .copied()
                .map(u32::from),
            control_locked: plugin.activation_locked,
            formation_init_result: if plugin.activation_locked
                && plugin.ids[0] != CONTROL_FORMATION as u16
            {
                -1
            } else {
                0
            },
            skill,
            skill_level,
            intensify_link: character.revisions.intensify_link,
            intensify_link_max: character.revisions.intensify_link_max,
            save_volty: character.revisions.save_volty,
            damage: character.last_damage.map(|hit| FormationDamage {
                time: hit.time,
                damage: hit.damage as i32,
                kind: hit.kind,
            }),
            last_attack_frame: (character.attack_started_at >= 0.0)
                .then_some(character.attack_started_at as i32),
            hp: character.hp as i32,
            hp_max: character.hp_max as i32,
            position: character.position,
            yaw: character.yaw,
            radius,
            collision_radius: field.collision_present.then_some(radius),
            model_motion_running: field.anim.running().is_some(),
        })
    }
    pub(super) fn battle_formation_actors(&self) -> io::Result<Vec<FormationActor>> {
        self.battle
            .characters
            .iter()
            .filter(|c| !c.effect)
            .map(|c| self.battle_formation_actor(c.actor))
            .collect()
    }
    pub(super) fn battle_can_formation(&self, id: i32, leader: ActorId) -> io::Result<bool> {
        let actors = self.battle_formation_actors()?;
        let leader = actors
            .iter()
            .find(|a| a.identity.actor == leader)
            .ok_or_else(|| invalid("formation leader facts absent"))?;
        let allowed = self
            .battle
            .formations
            .manager(leader.identity.actor)
            .is_none_or(FormationManager::can_finish);
        let flags = self.battle_formation_flags(id, leader.identity.actor)?;
        Ok(eligible_members(id, leader, &actors, &flags, allowed)?.is_some())
    }

    /// The flags a link reads its members' places from. With a Keyblade, a
    /// link with any member left unplaced uses the starting layout: each
    /// party member at its own party place.
    fn battle_formation_flags(
        &self,
        id: i32,
        leader: ActorId,
    ) -> io::Result<std::borrow::Cow<'_, crate::flags::EventFlags>> {
        let flags = &self
            .session_seed
            .as_ref()
            .ok_or_else(|| invalid("formation config flags absent"))?
            .state
            .flags;
        let Some(row) = usize::try_from(id - 1)
            .ok()
            .and_then(|at| SLOT_FLAGS.get(at))
        else {
            return Ok(std::borrow::Cow::Borrowed(flags));
        };
        if !self.kh2_combo_owner(leader) {
            return Ok(std::borrow::Cow::Borrowed(flags));
        }
        let mut unplaced = false;
        for index in 0..row.len() as i16 {
            unplaced |= formation_slot(id, index, flags)?.is_none();
        }
        if !unplaced {
            return Ok(std::borrow::Cow::Borrowed(flags));
        }
        let mut flags = flags.clone();
        for (place, &first) in row.iter().enumerate() {
            for bit in 0..3 {
                flags.set(first + bit, place & (1 << bit) != 0);
            }
        }
        Ok(std::borrow::Cow::Owned(flags))
    }
    pub(super) fn battle_start_formation(
        &mut self,
        assets: &mut dyn EventAssets,
        id: i32,
        leader: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        self.battle_start_formation_runtime(
            assets,
            id,
            leader,
            &mut BattleFormationRuntime::Random(random),
        )
    }
    pub(super) fn battle_start_formation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: i32,
        leader: ActorId,
        interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        self.battle_start_formation_runtime(
            assets,
            id,
            leader,
            &mut BattleFormationRuntime::Full(interpreter),
        )
    }
    fn battle_start_formation_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        id: i32,
        leader: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<bool> {
        if !self.battle_can_formation(id, leader)? {
            return Ok(false);
        }
        if self.battle.formations.manager(leader).is_some() {
            self.battle_end_formation_runtime(assets, leader, id != 0, runtime)?;
        }
        if id <= 0 {
            return Ok(true);
        }
        let actors = self.battle_formation_actors()?;
        let flags = self.battle_formation_flags(id, leader)?.into_owned();
        let output = self.battle.formations.start(id, leader, &actors, &flags)?;
        let accepted = output.accepted;
        self.battle_apply_formation_output_runtime(assets, output, runtime)?;
        Ok(accepted)
    }
    pub(super) fn battle_set_character_position(
        &mut self,
        id: ActorId,
        position: [f32; 3],
    ) -> io::Result<()> {
        if position.iter().any(|value| !value.is_finite()) {
            return Err(invalid("nonfinite battle position"));
        }
        self.actors
            .get_mut(id)
            .ok_or_else(|| invalid("battle position field actor absent"))?
            .set_local_position(Vector3 {
                x: position[0],
                y: position[1],
                z: position[2],
            });
        self.battle
            .character_mut(id)
            .ok_or_else(|| invalid("battle position parameter actor absent"))?
            .position = position;
        Ok(())
    }
    pub(super) fn battle_formation_cannot_move_point(
        &self,
        leader: ActorId,
        slot: u8,
    ) -> io::Result<Option<[f32; 3]>> {
        if slot >= 4 {
            return Err(invalid("formation cannot-move slot outside four slots"));
        }
        Ok(self
            .battle
            .progression
            .formation_cannot_move
            .get(&(leader, slot))
            .copied())
    }
    pub(super) fn battle_set_formation_cannot_move_point(
        &mut self,
        leader: ActorId,
        slot: u8,
        point: Option<[f32; 3]>,
    ) -> io::Result<()> {
        if slot >= 4 || point.is_some_and(|p| p.iter().any(|value| !value.is_finite())) {
            return Err(invalid("invalid formation cannot-move marker"));
        }
        if let Some(point) = point {
            self.battle
                .progression
                .formation_cannot_move
                .insert((leader, slot), point);
        } else {
            self.battle
                .progression
                .formation_cannot_move
                .remove(&(leader, slot));
        }
        Ok(())
    }
    pub(super) fn battle_formation_pause_running(&self) -> bool {
        self.battle.progression.formation_pause.is_some()
    }
    pub(crate) fn battle_formation_pause_run(&mut self, sync: f32) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("invalid formation pause sync"));
        }
        if let Some(mut pause) = self.battle.progression.formation_pause.take() {
            if !self.in_game_pause.holds_simulation()
                && (self.scheduled_visuals.is_none()
                    || self.scheduled_formation == Some(pause.leader))
            {
                pause.remaining -= sync;
                if pause.remaining <= 0.0 {
                    pause.restore(self)?;
                }
            }
            self.battle.progression.formation_pause = Some(pause);
        }
        Ok(())
    }
    fn battle_set_formation_pause(&mut self, leader: ActorId, active: bool) -> io::Result<()> {
        if active {
            if self.battle.progression.formation_pause.is_some() {
                return Err(invalid("formation pause task already running"));
            }
            self.battle.progression.formation_pause = Some(FormationPause::new(self, leader)?);
            self.scheduled_formation = None;
        } else if let Some(mut pause) = self.battle.progression.formation_pause.take() {
            if pause.leader != leader {
                self.battle.progression.formation_pause = Some(pause);
                return Err(invalid("formation pause deleted by a different leader"));
            }
            pause.restore(self)?;
        }
        Ok(())
    }
    pub(super) fn battle_end_formation(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
        forced: bool,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_end_formation_runtime(
            assets,
            leader,
            forced,
            &mut BattleFormationRuntime::Random(random),
        )
    }
    pub(super) fn battle_end_formation_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
        forced: bool,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.battle_end_formation_runtime(
            assets,
            leader,
            forced,
            &mut BattleFormationRuntime::Full(interpreter),
        )
    }
    fn battle_end_formation_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
        forced: bool,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let Some(index) = self
            .battle
            .formations
            .managers
            .iter()
            .position(|m| m.leader.actor == leader)
        else {
            return Ok(());
        };
        let mut manager = self.battle.formations.managers.remove(index);
        let mut actions = std::mem::take(&mut manager.actions);
        let mut snapshot = manager.clone();
        snapshot.actions = actions.clone();
        self.battle.formations.managers.insert(index, snapshot);
        let result = actions.delete(
            &mut manager,
            &mut BattleFormationHost::with_runtime(self, assets, runtime.reborrow(), Some(leader)),
        );
        let live = self.battle_take_formation_snapshot(leader)?;
        manager.summon_count = live.summon_count;
        manager.circle_ready = live.circle_ready;
        manager.actions = actions;
        if let Err(error) = result {
            self.battle.formations.managers.insert(index, manager);
            return Err(error);
        }
        let actors = self.battle_formation_actors()?;
        let snapshot = manager.clone();
        let output = manager.delete(forced, &actors)?;
        // The navigator's exit still reads original members and regulation
        // points; the summon's finish writes the live manager before final
        // release.
        self.battle.formations.managers.insert(index, snapshot);
        let result = self.battle_apply_formation_output_runtime(assets, output, runtime);
        let live = self.battle_take_formation_snapshot(leader)?;
        if let Err(error) = result {
            manager.summon_count = live.summon_count;
            self.battle.formations.managers.insert(index, manager);
            return Err(error);
        }
        Ok(())
    }

    fn battle_take_formation_snapshot(&mut self, leader: ActorId) -> io::Result<FormationManager> {
        let index = self
            .battle
            .formations
            .managers
            .iter()
            .position(|manager| manager.leader.actor == leader)
            .ok_or_else(|| invalid("synchronous formation callback retired its manager"))?;
        Ok(self.battle.formations.managers.remove(index))
    }
    /// The standard action's character-deleted handler on the leader `leader`:
    /// its formation manager's own handler runs. Deleting a battle character
    /// reaches it in the leader's slot turn.
    pub(super) fn battle_formation_character_deleted_for(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("formation deletion follows character retirement"))?
            .clone();
        if leader == id || self.battle.formations.manager_mut(leader).is_none() {
            return Ok(());
        }
        {
            let manager = self
                .battle
                .formations
                .manager_mut(leader)
                .ok_or_else(|| invalid("formation deletion notification manager absent"))?;
            let mut actions = std::mem::take(&mut manager.actions);
            actions.character_deleted(manager, id, character.order.character, character.owner);
            manager.actions = actions;
            if manager
                .members
                .iter()
                .any(|member| member.is_some_and(|m| m.actor == id))
            {
                self.battle_leave_formation(assets, id, leader, random)?;
            }
        }
        Ok(())
    }
    /// The standard action's process tail, after its tactics sequencer.
    pub(super) fn battle_formation_run_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.battle_formation_run_runtime(
            assets,
            leader,
            sync,
            &mut BattleFormationRuntime::Full(interpreter),
        )
    }
    fn battle_formation_run_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
        sync: f32,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let Some(index) = self
            .battle
            .formations
            .managers
            .iter()
            .position(|m| m.leader.actor == leader)
        else {
            return Ok(());
        };
        let mut manager = self.battle.formations.managers.remove(index);
        let mut actions = std::mem::take(&mut manager.actions);
        let frame = FormationActionFrame {
            sync,
            // The Square link reads three accumulator lanes before any local
            // store, and its caller passes no seed, so they would hold stale
            // stack scratch. Start the centroid sum at zero explicitly so a
            // normal Square Link cannot depend on host stack contents.
            square_accumulator: Some([0.0; 3]),
        };
        let result = (|| {
            actions.pre_base(
                &mut manager,
                &mut BattleFormationHost::with_runtime(
                    self,
                    assets,
                    runtime.reborrow(),
                    Some(leader),
                ),
                frame,
            )?;
            let actors = self.battle_formation_actors()?;
            let ground_height = if manager.id == 3 && manager.state == FormationState::Active {
                let position = actors
                    .iter()
                    .find(|a| a.identity.actor == leader)
                    .ok_or_else(|| invalid("Line formation leader absent"))?
                    .position;
                let mut host = BattleFormationHost::with_runtime(
                    self,
                    assets,
                    runtime.reborrow(),
                    Some(leader),
                );
                match host.execute(FormationActionCommand::TerrainHeight { position })? {
                    FormationActionReply::Float(height) => Some(height),
                    _ => return Err(invalid("formation terrain height reply invalid")),
                }
            } else {
                None
            };
            let pause_timer = self
                .battle
                .progression
                .formation_pause
                .as_ref()
                .filter(|pause| pause.leader == leader)
                .map(|pause| pause.remaining);
            let halting = self.in_game_pause.holds_simulation() || self.battle.scene_mode != 0;
            let output = manager.tick(
                &actors,
                FormationFrame {
                    sync,
                    battle_halting: halting,
                    pause_timer,
                    ground_height,
                    leader_target: self.battle.character(leader).and_then(|c| c.target),
                },
                runtime.random(),
            )?;
            // The live manager remains visible to synchronous script callbacks
            // and shockwave cost acknowledgements while applying its output.
            self.battle
                .formations
                .managers
                .insert(index, manager.clone());
            let result = self.battle_apply_formation_output_runtime(assets, output, runtime);
            manager = self.battle_take_formation_snapshot(leader)?;
            result?;
            actions.post_base(
                &mut manager,
                &mut BattleFormationHost::with_runtime(
                    self,
                    assets,
                    runtime.reborrow(),
                    Some(leader),
                ),
                frame,
            )
        })();
        manager.actions = actions;
        self.battle.formations.managers.insert(index, manager);
        result?;
        if self
            .battle
            .formations
            .manager(leader)
            .is_some_and(|m| m.broken)
        {
            self.battle_end_formation_runtime(assets, leader, false, runtime)?;
        }
        Ok(())
    }
    fn battle_apply_formation_output(
        &mut self,
        assets: &mut dyn EventAssets,
        output: FormationOutput,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_apply_formation_output_runtime(
            assets,
            output,
            &mut BattleFormationRuntime::Random(random),
        )
    }
    /// The manager's start: delete tactics, withdraw every matching source
    /// modifier, then set the action's formation bits. The immutable overlay
    /// slice is already loaded for battle; this edge performs no source I/O.
    fn battle_initialize_formation_member(
        &mut self,
        runtime: &mut BattleFormationRuntime<'_>,
        actor: ActorId,
        active: bool,
    ) -> io::Result<()> {
        if active {
            let types: [u8; 8] = self
                .battle
                .tables
                .as_ref()
                .and_then(|tables| {
                    let start = 0x3f3770 - 0x3f2cc0;
                    tables.battle_window_native.get(start..start + 8)
                })
                .ok_or_else(|| invalid("formation Start modifier table is not prepared"))?
                .try_into()
                .map_err(|_| invalid("formation Start modifier table extent differs"))?;
            self.battle_delete_tactics(actor, -1)?;
            let attached = self.battle.plugins.get(&actor).is_some_and(|p| p.attached);
            for kind in types {
                for group in [0, 1, 9, 0xb] {
                    let id = u32::from(kind) | (group << 12);
                    // Aborting a special effect retries the manager's
                    // first-match removal until no match remains.
                    while self.battle.effects.contains(
                        self.battle_effect_identity(actor)?,
                        id,
                        0xffff,
                    ) {
                        let output =
                            self.battle_abort_special_effect(actor, id, 0xffff, None, attached)?;
                        self.battle_apply_effect_output_with_random(
                            output,
                            Some(runtime.random()),
                        )?;
                    }
                }
            }
        }
        let standard_action = self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|p| p.ids[2] == 0x301);
        if let Some(character) = self.battle.character_mut(actor) {
            character.teammate_collision_disabled = active;
            // The base action's second formation-member setter does nothing.
            if standard_action {
                character.action.formation_active = active;
            }
        } else if active {
            return Err(invalid("formation Start member has no battle character"));
        }
        // Effects' ordinary callbacks are flushed by the surrounding full
        // formation output owner, preserving its live Interpreter.
        Ok(())
    }
    fn battle_apply_formation_output_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        output: FormationOutput,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        for command in output.commands {
            use FormationCommand as C;
            match command {
                C::Action(command) => {
                    BattleFormationHost::with_runtime(self, assets, runtime.reborrow(), None)
                        .execute(command)?;
                }
                C::Control {
                    actor,
                    id,
                    previous,
                } => {
                    if let Some(previous) = previous {
                        self.battle.progression.previous_controls.insert(
                            actor,
                            u16::try_from(previous).map_err(|_| {
                                invalid("formation previous controller exceeds native u16")
                            })?,
                        );
                    }
                    self.battle_activate_plugin(
                        assets,
                        runtime.interpreter(),
                        actor,
                        u16::try_from(id)
                            .map_err(|_| invalid("formation control ID exceeds native u16"))?,
                        0,
                    )?;
                }
                C::InitControl {
                    actor,
                    leader,
                    slot,
                } => {
                    if self
                        .battle
                        .plugins
                        .get(&actor)
                        .is_none_or(|p| p.ids[0] != CONTROL_FORMATION as u16)
                    {
                        continue;
                    }
                    if !self.battle.formations.manager(leader).is_some_and(|m| {
                        m.members[usize::from(slot)].is_some_and(|m| m.actor == actor)
                    }) {
                        continue;
                    }
                    if self.battle.progression.navigators.contains_key(&actor) {
                        match &mut *runtime {
                            BattleFormationRuntime::Full(interpreter) => self
                                .battle_navigation_delete_with_scripts(
                                    assets,
                                    actor,
                                    interpreter,
                                )?,
                            BattleFormationRuntime::Random(random) => {
                                self.battle_navigation_delete(assets, actor, random)?
                            }
                        }
                    }
                    let formation = self
                        .battle
                        .formations
                        .manager(leader)
                        .ok_or_else(|| invalid("formation vanished during navigator deletion"))?
                        .id;
                    self.battle.progression.navigators.insert(
                        actor,
                        FormationNavigation::new(
                            actor,
                            leader,
                            slot,
                            u8::try_from(formation).map_err(|_| {
                                invalid("formation navigator ID outside native byte")
                            })?,
                        )?,
                    );
                    self.battle_navigation_initialize(assets, actor, runtime.random())?;
                    self.battle
                        .formations
                        .manager_mut(leader)
                        .ok_or_else(|| {
                            invalid("formation vanished during navigator initialization")
                        })?
                        .summon_started()?;
                }
                C::MemberAssigned {
                    actor,
                    leader,
                    slot,
                    assigned,
                } => {
                    if assigned {
                        self.battle
                            .progression
                            .formation_members
                            .insert(actor, (leader, slot));
                    } else {
                        if self.battle.progression.navigators.contains_key(&actor) {
                            match &mut *runtime {
                                BattleFormationRuntime::Full(interpreter) => self
                                    .battle_navigation_delete_with_scripts(
                                        assets,
                                        actor,
                                        interpreter,
                                    )?,
                                BattleFormationRuntime::Random(random) => {
                                    self.battle_navigation_delete(assets, actor, random)?
                                }
                            }
                        }
                        self.battle.progression.formation_members.remove(&actor);
                        self.battle
                            .progression
                            .formation_cannot_move
                            .remove(&(leader, slot));
                        if let Some(character) = self.battle.character_mut(actor) {
                            character.action.formation_active = false;
                        }
                    }
                }
                C::MemberInitialization { actor, active } => {
                    self.battle_initialize_formation_member(runtime, actor, active)?;
                }
                C::MemberRules { actor, rules } => {
                    let character = self
                        .battle
                        .character_mut(actor)
                        .ok_or_else(|| invalid("formation rules actor absent"))?;
                    character.action.formation_member = rules.formation_member;
                    character.action.attack_not_move = rules.attack_not_move;
                    character.action.prohibit_attack = rules.prohibit_attack;
                    character.action.prohibit_chain = rules.prohibit_chain_attack;
                    character.action.prohibit_guard = rules.prohibit_guard;
                    character.additional_hitmark = rules.additional_hitmark;
                    if character.hp_writable {
                        character.action.untargetable = rules.untargetable;
                    }
                    character.action.attack_speed = rules.attack_speed;
                    if rules.used_formation {
                        self.battle.progression.used_formation.insert(actor);
                    }
                }
                C::ExecuteEffect { target, id, value } => {
                    self.battle_execute_special_effect_runtime(
                        assets,
                        EffectRequest {
                            id,
                            value,
                            executor: None,
                            target,
                            damage: 0,
                            aux: -1,
                            result_flags: [0; 2],
                        },
                        runtime,
                    )?;
                }
                C::ReplaceSkills { actor, skills } => {
                    let hp = self
                        .battle
                        .character(actor.actor)
                        .ok_or_else(|| invalid("formation skill actor absent"))?
                        .hp;
                    let attached = self
                        .battle
                        .plugins
                        .get(&actor.actor)
                        .is_some_and(|p| p.attached);
                    let output =
                        self.battle_abort_special_effect_group(actor.actor, 0xc, attached)?;
                    self.battle_apply_effect_output(assets, &output)?;
                    let tables = self.battle_effect_tables()?;
                    for (skill, level) in skills {
                        let subject = super::battle_effects::effect_subject(
                            &self.battle.characters,
                            &self.battle.parameters,
                            &self.battle.progression,
                            actor.actor,
                        )?;
                        let frame = self.battle_effect_frame(false);
                        let output = self.battle.effects.execute_skill(
                            &subject,
                            skill,
                            level,
                            &tables.skill_effects,
                            frame,
                            runtime.random(),
                        )?;
                        self.battle_apply_effect_output_with_random(
                            output,
                            Some(runtime.random()),
                        )?;
                    }
                    self.battle
                        .character_mut(actor.actor)
                        .ok_or_else(|| {
                            invalid("formation member retired during skill replacement")
                        })?
                        .hp = hp;
                    self.battle_publish_effect_parameters();
                }
                C::ClearEffectGroup { actor, group } => {
                    let attached = self.battle.plugins.get(&actor).is_some_and(|p| p.attached);
                    let output = self.battle_abort_special_effect_group(actor, group, attached)?;
                    self.battle_apply_effect_output(assets, &output)?;
                }
                C::AddVolty { actor, amount } => self.battle_add_volty(actor, amount)?,
                C::DeleteShowingBanter => {
                    self.battle_delete_showing_conversation(assets, runtime.interpreter(), true)?
                }
                C::Pause { leader, active } => self.battle_set_formation_pause(leader, active)?,
                C::ClearAttackDisplacement { actor } => {
                    self.battle_clear_attack_displacement(actor)?
                }
                C::CureHp { actor, amount } => {
                    self.battle_cure_hp(assets, actor, amount as u32, false)?
                }
                C::SurroundWindow { actor, active } => {
                    self.battle_change_status_icon(actor, 3, u8::from(active))?
                }
                C::CreateSurroundArea {
                    actor,
                    leader,
                    members,
                } => {
                    let handle = self.battle_surround_area_create_with_scripts(
                        assets,
                        runtime.interpreter(),
                        actor,
                        members,
                    )?;
                    self.battle
                        .formations
                        .manager_mut(leader)
                        .ok_or_else(|| invalid("Surround area manager absent"))?
                        .surround_area = handle;
                }
                C::DeleteSurroundArea { handle } => {
                    self.battle_surround_area_delete_with_scripts(
                        assets,
                        runtime.interpreter(),
                        handle,
                    )?;
                }
                C::CollisionRadius { actor, radius } => {
                    // An absent collision is inert; otherwise Guard changes
                    // the cached collision radius, independently of Walk.
                    self.battle_set_move_collision_radius(actor, radius)?;
                }
                C::Shockwave {
                    leader,
                    position,
                    radius,
                    attack_type,
                    sub_type,
                    cost,
                } => {
                    let created = self
                        .battle_make_shockwave_with_scripts(
                            assets,
                            runtime.interpreter(),
                            leader,
                            leader,
                            position,
                            radius,
                            attack_type,
                            sub_type,
                        )?
                        .is_some();
                    self.battle
                        .formations
                        .manager_mut(leader)
                        .ok_or_else(|| invalid("formation shockwave manager absent"))?
                        .acknowledge_shockwave(cost, created)?;
                }
                C::BreakRecoil {
                    actor,
                    speed,
                    angle,
                    yaw,
                } => {
                    self.battle_damage_motion_only(
                        assets,
                        actor,
                        speed,
                        angle,
                        yaw,
                        0xff,
                        false,
                        runtime.random(),
                    )?;
                }
                command => {
                    if !self.battle_formation_presentation_with_scripts(
                        assets,
                        runtime.interpreter(),
                        &command,
                    )? {
                        return Err(invalid(
                            "native formation presentation command has no owner",
                        ));
                    }
                }
            }
        }
        self.battle_flush_effects_runtime(assets, runtime)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_formation.rs"]
mod initialization_tests;
