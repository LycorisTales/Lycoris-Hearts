//! Battle control (0x100) and move (0x500) plugin adapters for the existing
//! character owners. Movement selects the animation input; horizontal position
//! still comes from the authored root motion and the move/floor-follow stages.
use super::{EventAssets, World, fall_ground::PreparedFallGround};
use crate::{
    actors::ActorId,
    combat::{
        action::{ActionEffect, ApproachStatus, AttackRequest, ailment_can_item},
        control::{
            CameraEffect, CameraFacts, PadAction, PadFacts, RotationEffect, TargetCandidate,
            TargetFacts, confusion_target,
        },
        movement::{
            ApproachGeometry, AttackApproach, LandscapeLine, MovementFacts, MovementKind,
            MovementQuery, MovementRequest, MovementResult, MovementTarget, Steering,
            SteeringCharacter, SteeringQuery, WalkCollision, WalkFloorFacts, can_walk_2d,
            movement_motion, obstacle_direction, special_stop_2d,
        },
    },
    fall_control::{FallQueries, NativeQuad},
    interpreter::Interpreter,
    placement::Posture,
    rng::EngineRandom,
};
use std::{cell::RefCell, collections::BTreeMap, io};

struct BattleMovementQuery {
    targets: BTreeMap<ActorId, MovementTarget>,
    characters: Vec<SteeringCharacter>,
    forward: [f32; 3],
    collision: Option<WalkCollision>,
    team: u8,
    lines: Vec<LandscapeLine>,
    approach: Option<ApproachGeometry>,
    cached_floor_height: Option<f32>,
    ground: Option<RefCell<PreparedFallGround>>,
}

impl MovementQuery for BattleMovementQuery {
    fn target(&self, target: ActorId) -> Option<MovementTarget> {
        self.targets.get(&target).copied()
    }
    fn steer(&self, request: SteeringQuery) -> io::Result<Steering> {
        obstacle_direction(
            request,
            self.forward,
            self.collision.map_or(0.0, |collision| collision.radius),
            self.team,
            &self.characters,
            &self.lines,
        )
        .map_err(|error| {
            invalid(&format!(
                "{error}; steering_query={request:?} forward={:?} collision={:?} team={} characters={:?} lines={:?}",
                self.forward, self.collision, self.team, self.characters, self.lines,
            ))
        })
    }
    fn approach(
        &self,
        _owner: ActorId,
        _target: ActorId,
        _physical: bool,
    ) -> io::Result<ApproachGeometry> {
        self.approach
            .ok_or_else(|| invalid("battle approach geometry was not prepared"))
    }
    fn special_stop(&self, owner: ActorId, target: ActorId) -> io::Result<bool> {
        let own = self
            .targets
            .get(&owner)
            .ok_or_else(|| invalid("movement owner disappeared"))?;
        let target = self
            .targets
            .get(&target)
            .ok_or_else(|| invalid("movement target disappeared"))?;
        special_stop_2d(own.position, target.position, self.collision, &self.lines)
    }
    fn floor_height(&self, _owner: ActorId, position: [f32; 3]) -> io::Result<f32> {
        // The ground-height query reads the collision class's floor first.
        // Only a missing class or its -10,000,000 sentinel queries terrain.
        if let Some(height) = self.cached_floor_height {
            return Ok(height);
        }
        self.ground
            .as_ref()
            .ok_or_else(|| invalid("flying height source was not prepared"))?
            .borrow_mut()
            .height(NativeQuad::from_f32([
                position[0],
                position[1],
                position[2],
                1.0,
            ]))
    }
}

impl World {
    /// The halt function belongs to the selected control object. Pad masks replace
    /// signal slots. AI and formation controls use the low six bits as the bit index.
    #[expect(
        clippy::too_many_arguments,
        reason = "Selected cached control and actual interpreter/shared RNG remain explicit"
    )]
    fn battle_selected_control_halt(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        selected: u16,
        mask: u32,
        signal: u8,
        interpreter: Option<&mut Interpreter>,
        random: Option<&mut EngineRandom>,
    ) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("FunctionHalt control owner is absent"))?;
        match selected {
            0x101 => plugin
                .pad
                .as_mut()
                .ok_or_else(|| invalid("FunctionHalt selected Pad was not instantiated"))?
                .function_halt(mask, signal)?,
            0x102 | 0x104 => {
                // The EE variable shift uses the low five bits before sb.
                let bit = (1u32 << (signal & 31)) as u8;
                let paused = plugin.control_halt_masks.entry(selected).or_default();
                let was_paused = *paused != 0;
                if mask & 0x3f != 0 {
                    *paused |= bit;
                } else {
                    *paused &= !bit;
                }
                let now_paused = *paused != 0;
                if selected == 0x104 {
                    if let Some(navigation) = self.battle.progression.navigators.get_mut(&id) {
                        navigation.pause_mask = *paused;
                    }
                } else {
                    plugin.ai_aux.paused = now_paused;
                    if was_paused != now_paused {
                        self.battle_ai_function_halt(assets, id, interpreter, random)?;
                    }
                }
            }
            // The base and Escape controls inherit the no-op virtual method.
            0x100 | 0x103 => {}
            _ => return Err(invalid("unknown control FunctionHalt owner")),
        }
        Ok(())
    }

    pub(crate) fn battle_function_halt_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        mask: u32,
        signal: u8,
        interpreter: Option<&mut Interpreter>,
        random: Option<&mut EngineRandom>,
    ) -> io::Result<()> {
        let selected = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("FunctionHalt character is absent"))?
            .ids[0];
        self.battle_selected_control_halt(assets, id, selected, mask, signal, interpreter, random)
    }

    /// Control message 1 halts the control with the payload, including an
    /// instantiated inactive control selected by an EVD command.
    pub(crate) fn battle_control_message(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        id: ActorId,
        selected: u16,
        message: u16,
        payload: u32,
    ) -> io::Result<i32> {
        if message != 1 {
            return Ok(-1);
        }
        let Some(plugin) = self.battle.plugins.get(&id) else {
            return Ok(-1);
        };
        if selected != plugin.ids[0]
            && selected != 0x100
            && !plugin.cached_ids[0].contains(&selected)
        {
            return Ok(-1);
        }
        self.battle_selected_control_halt(assets, id, selected, payload, 0, interpreter, None)?;
        Ok(0)
    }

    pub(crate) fn battle_set_move_reflect(&mut self, id: ActorId, enabled: bool) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("MoveReflect motion owner is absent"))?;
        plugin.motion_flags = (plugin.motion_flags & !6) | 4 | if enabled { 2 } else { 0 };
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("MoveReflect actor is absent"))?;
        actor
            .animation
            .publication_flags_91
            .set_move_reflect(enabled);
        actor.anim.set_move_reflect(enabled);
        actor.render.differential_motion = enabled;
        Ok(())
    }

    /// The attacker's active control receives the attack-hit notification.
    /// Only player and AI controls act on it.
    pub(crate) fn battle_control_hit_feedback(&mut self, id: ActorId) -> io::Result<()> {
        let Some(plugin) = self.battle.plugins.get_mut(&id) else {
            return Ok(());
        };
        match plugin.ids[0] {
            0x101 => {
                if let Some(pad) = plugin.pad.as_mut() {
                    pad.hit_feedback();
                }
            }
            // Hits resolve outside the engine's runs, so the engine is never
            // lent here.
            0x102 => {
                if let Some(engine) = plugin.ai.as_mut() {
                    engine.attack_hit();
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn battle_hit_feedback(
        &mut self,
        _assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        self.battle_control_hit_feedback(id)
    }

    pub(crate) fn battle_struggle_feedback(
        &mut self,
        _assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        if let Some(plugin) = self.battle.plugins.get_mut(&id)
            && plugin.ids[0] == 0x101
            && let Some(pad) = plugin.pad.as_mut()
        {
            pad.struggle_feedback();
        }
        Ok(())
    }

    fn battle_body_feedback(&mut self, id: ActorId, delta: f32) -> io::Result<()> {
        if delta == 0.0 {
            return Ok(());
        }
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("Pad body feedback actor is absent"))?;
        if let Some(node) = actor.animation.applied.node_named(b"Bip01")
            && let Some(current) = actor.animation.applied.point(node)
        {
            let mut position = current.position;
            position[0] += delta;
            actor
                .animation
                .applied
                .apply_dynamics_node(node as u32, position, current.rotation);
        }
        Ok(())
    }

    pub(crate) fn battle_start_movement(
        &mut self,
        id: ActorId,
        request: MovementRequest,
    ) -> io::Result<()> {
        let extent = self
            .battle
            .parameters
            .get(&id)
            .map_or(0.0, |parameters| parameters.weapon_reach);
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("battle move plugin is absent"))?;
        let area = plugin.movement.start(id, request, extent)?;
        if let Some(area) = area {
            // A physical approach's begin callback sets the collision size
            // before its first near query. The published range alone does not
            // change the live mask-4 RTA.
            self.battle_set_collision_area(id, area.range, area.angle)?;
            let character = self
                .battle
                .character_mut(id)
                .ok_or_else(|| invalid("battle movement character is absent"))?;
            character.collision.attack_range = area.range;
            character.collision.attack_angle = area.angle;
        }
        Ok(())
    }

    pub(crate) fn battle_stop_movement(&mut self, id: ActorId) -> io::Result<()> {
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("battle move plugin is absent"))?
            .movement
            .stop();
        Ok(())
    }

    pub(crate) fn battle_control_action_effect(
        &mut self,
        _assets: &mut dyn EventAssets,
        id: ActorId,
        effect: &ActionEffect,
    ) -> io::Result<bool> {
        match *effect {
            ActionEffect::Approach {
                target,
                attack_motion,
            } => {
                // The motion's attack parameter (selector 0) is captured and
                // passed to the approach. The active motion's parameter
                // selector stays -1 during approach.
                let attack = self.battle_attack_for_motion(id, attack_motion, 0)?;
                let active = self.battle.formations.managers.iter().any(|manager| {
                    !manager.broken
                        && (manager.leader.actor == id
                            || manager
                                .members
                                .iter()
                                .flatten()
                                .any(|member| member.actor == id))
                });
                self.battle_start_movement(
                    id,
                    MovementRequest::Attack {
                        target,
                        mode: -1,
                        magnitude: 1.0,
                        flags: 3 | if active { 8 } else { 0 },
                        attack: AttackApproach {
                            stop_range: attack.stop_range,
                            class: attack.damage.attack_class,
                            reach: attack.reach,
                            angle: attack.attack_angle,
                            weapon_extent: attack.damage.flags & 4 != 0,
                        },
                    },
                )?;
            }
            ActionEffect::StopMovement => self.battle_stop_movement(id)?,
            ActionEffect::RotateTo { target, frames } => {
                self.battle_rotate_to(id, target, frames)?
            }
            ActionEffect::StopRotation => self.battle_stop_rotation(id)?,
            ActionEffect::FreezeRotation => self.battle_freeze_rotation(id)?,
            ActionEffect::TurnToYaw(yaw) => self.battle_turn_to_yaw(id, yaw),
            ActionEffect::SnapPosture => self.battle_snap_posture(id)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The action's turn lifetime is maintained by its action state. The
    /// field controller receives an unbounded yaw capture with the action's
    /// own turn speed, never an interpolation duration.
    pub(crate) fn battle_rotate_to(
        &mut self,
        id: ActorId,
        target: ActorId,
        frames: f32,
    ) -> io::Result<()> {
        if !frames.is_finite() {
            return Err(invalid("invalid battle rotation duration"));
        }
        let target = self
            .battle
            .character(target)
            .ok_or_else(|| invalid("battle rotation target is absent"))?;
        let character = target.order.character;
        let variant = target.order.instance;
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("battle rotation actor is absent"))?;
        actor.rotate.arm(
            crate::movement::RotateCapture::Character {
                character,
                variant,
                offset: [0.0; 3],
                copy_posture: false,
            },
            -1.0,
            2,
            Posture::default(),
            actor.placement.posture,
        );
        let speed = actor
            .default_rotation_speed
            .map_or(f32::from_bits(0x3ea0_d97c), |speed| speed * 2.0);
        actor
            .rotate
            .set_speed_limit(speed, 0.0, actor.default_rotation_speed);
        Ok(())
    }

    /// Smooths the facing toward a yaw at the damage turn speed. A missing
    /// actor turns nothing.
    pub(crate) fn battle_turn_to_yaw(&mut self, id: ActorId, yaw: f32) {
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        let target = Posture::from_yaw(yaw);
        let speed = f32::from_bits(0x3e20_d97c);
        actor.rotate.set_chara_posture_smooth(target);
        actor
            .rotate
            .set_speed_limit(speed, 0.0, actor.default_rotation_speed);
    }

    pub(crate) fn battle_freeze_rotation(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("battle rotation actor absent"))?;
        actor.rotate.set_chara_posture_smooth(actor.rotate.current);
        Ok(())
    }

    /// Both rotate postures take the model's current quaternion, identity for
    /// a null model; the mode and capture are kept.
    pub(crate) fn battle_snap_posture(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("battle posture actor absent"))?;
        if !actor.data_attached {
            actor.rotate.set_chara_quaternion([0.0, 0.0, 0.0, 1.0]);
            return Ok(());
        }
        let posture = actor.local_posture();
        let quaternion = if actor.rotate.current == posture {
            actor.rotate.current_quaternion()
        } else {
            crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
        };
        actor.rotate.set_chara_quaternion(quaternion);
        actor.set_local_posture(actor.rotate.current);
        Ok(())
    }

    pub(crate) fn battle_stop_rotation(&mut self, id: ActorId) -> io::Result<()> {
        self.battle_freeze_rotation(id)?;
        if let Some(plugin) = self.battle.plugins.get_mut(&id) {
            plugin.rotation.stop();
        }
        Ok(())
    }

    pub(crate) fn battle_rotate_to_character(
        &mut self,
        id: ActorId,
        target: ActorId,
        angle: f32,
    ) -> io::Result<()> {
        let can_rotate = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("rotation character absent"))?
            .action
            .can_rotate();
        let effect = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("rotation plugin absent"))?
            .rotation
            .request(target, angle, can_rotate)?;
        if let Some(effect) = effect {
            self.battle_apply_rotation(id, effect)?;
        }
        Ok(())
    }

    pub(crate) fn battle_rotate_to_direction(
        &mut self,
        id: ActorId,
        angle: f32,
        force: bool,
    ) -> io::Result<()> {
        if !angle.is_finite() {
            return Err(invalid("battle rotation angle is not finite"));
        }
        self.battle_stop_rotation(id)?;
        if !force
            && !self
                .battle
                .character(id)
                .is_some_and(|character| character.action.can_rotate())
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "current motion prohibits rotation",
            ));
        }
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| invalid("rotation actor absent"))?;
        actor.rotate.arm(
            crate::movement::RotateCapture::Posture(Posture::from_yaw(angle)),
            -1.0,
            2,
            Posture::default(),
            actor.placement.posture,
        );
        actor
            .rotate
            .set_speed_limit(-1.0, 0.0, actor.default_rotation_speed);
        Ok(())
    }

    /// The action plugin keeps this request dormant while a finite facing
    /// timer takes precedence, and while the action's damage turn ran this
    /// process. Called after action effects have been applied.
    pub(crate) fn battle_rotation_run(&mut self, id: ActorId, damaged: bool) -> io::Result<()> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("rotation character absent"))?;
        if damaged || character.action.rotation_time != 0.0 {
            return Ok(());
        }
        let can_rotate = character.action.can_rotate();
        let target = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.rotation.target);
        let holding = target
            .and_then(|target| self.battle.character(target))
            .is_some_and(|target| target.action.grab.is_some());
        let effect = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("rotation plugin absent"))?
            .rotation
            .process(can_rotate, holding);
        if let Some(effect) = effect {
            self.battle_apply_rotation(id, effect)?;
        }
        Ok(())
    }

    fn battle_apply_rotation(&mut self, id: ActorId, effect: RotationEffect) -> io::Result<()> {
        match effect {
            RotationEffect::Freeze => self.battle_freeze_rotation(id),
            RotationEffect::Capture { target, angle } => {
                let target = self
                    .battle
                    .character(target)
                    .ok_or_else(|| invalid("rotation target absent"))?;
                let capture = crate::movement::RotateCapture::Character {
                    character: target.order.character,
                    variant: target.order.instance,
                    offset: [0.0; 3],
                    copy_posture: false,
                };
                let actor = self
                    .actors
                    .get_mut(id)
                    .ok_or_else(|| invalid("rotation actor absent"))?;
                actor.rotate.arm(
                    capture,
                    -1.0,
                    2,
                    Posture::from_yaw(angle),
                    actor.placement.posture,
                );
                actor
                    .rotate
                    .set_speed_limit(-1.0, 0.0, actor.default_rotation_speed);
                Ok(())
            }
        }
    }

    pub(crate) fn battle_rotation_difference(&mut self, id: ActorId) -> io::Result<()> {
        // The direction difference reads the live model positions and the
        // current owner yaw. Its target is the action's own target,
        // independent of the stored rotate capture or a later parameter
        // target write.
        let owner = self
            .actors
            .get(id)
            .ok_or_else(|| invalid("rotation actor absent"))?;
        let target = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("rotation battle character absent"))?
            .action
            .attack_target;
        let angle = if let Some(target) = target {
            let target = self
                .actors
                .get(target)
                .ok_or_else(|| invalid("action facing target absent"))?;
            // The model's position and rotation are local PRS even when an
            // attachment has a different published world placement. A null
            // model supplies zero vectors.
            let own_position = if owner.data_attached {
                owner.local_position()
            } else {
                crate::placement::Vector3::ZERO
            };
            let target_position = if target.data_attached {
                target.local_position()
            } else {
                crate::placement::Vector3::ZERO
            };
            let yaw = if owner.data_attached {
                let posture = owner.local_posture();
                let quaternion = if owner.rotate.current == posture {
                    owner.rotate.current_quaternion()
                } else {
                    crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
                };
                // The quaternion's Euler yaw.
                crate::particles::frame::quaternion_to_euler(quaternion)[1]
            } else {
                0.0
            };
            direction_difference(
                [own_position.x, own_position.z],
                [target_position.x, target_position.z],
                yaw,
            )
        } else {
            0.0
        };
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("rotation plugin absent"))?
            .direction_difference = angle;
        Ok(())
    }

    fn battle_move_direction(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        direction: [f32; 3],
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("battle movement character is absent"))?;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("battle movement plugin is absent"))?;
        let Some(motion) = movement_motion(
            direction,
            character.ailment,
            plugin.move_variant_attributes,
            character.controlled_hero,
            character.revisions.move_speed,
        ) else {
            return Ok(());
        };
        if character.action.can_rotate()
            && let Some(actor) = self.actors.get_mut(id)
        {
            // The move step looks at (x, 0, z).
            actor.rotate.set_chara_posture_smooth(look_at_posture([
                direction[0],
                0.0,
                direction[2],
            ]));
            // The move step immediately restores the character's authored
            // turn speed after the smooth posture set. That setter
            // clears the speed limit, so omitting this call changes every
            // moving AI turn into exponential interpolation.
            actor
                .rotate
                .set_speed_limit(-1.0, 0.0, actor.default_rotation_speed);
        }
        let motion_id = 3u8.wrapping_add(50u8.wrapping_mul(motion.variant));
        native_refusal(
            self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
                character.action.do_forward(
                    motion_id,
                    motion.rate,
                    false,
                    character.action_parameters(),
                    catalog,
                )
            }),
        )
    }

    /// The walk and special-stop tests read the field collision class's walk
    /// shape. The field walk's authored radius belongs to the field walk shape
    /// and may be absent while this independent collision class is present.
    fn battle_walk_collision(&self, id: ActorId) -> io::Result<Option<WalkCollision>> {
        let Some(actor) = self.actors.get(id).filter(|actor| actor.collision_present) else {
            return Ok(None);
        };
        Ok(Some(WalkCollision {
            flags: actor.floor.attribute,
            radius: self.battle_move_collision_radius(id)?,
        }))
    }

    /// Obstacle steering reads each other character's walk shape too.
    fn battle_steering_characters(&self) -> io::Result<Vec<SteeringCharacter>> {
        self.battle
            .characters
            .iter()
            .filter(|character| {
                self.actors
                    .get(character.actor)
                    .is_some_and(|actor| actor.collision_present)
            })
            .map(|character| {
                Ok(SteeringCharacter {
                    actor: character.actor,
                    position: character.position,
                    radius: self.battle_move_collision_radius(character.actor)?,
                    team: character.team,
                    effect: character.effect,
                    sucking: character.action.grab.is_some(),
                })
            })
            .collect()
    }

    /// Called in move-plugin order, after the action and parameter plugins. The action
    /// phase consumes the previous movement result; this phase publishes the
    /// result and direction for the next action tick.
    pub(crate) fn battle_movement_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(character) = self.battle.character(id).cloned() else {
            return Ok(());
        };
        let Some(plugin) = self.battle.plugins.get(&id) else {
            return Ok(());
        };
        let selected_control = plugin.ids[0];
        let mut movement = plugin.movement.clone();
        let need_lines = movement.request.is_some_and(|request| match request {
            MovementRequest::Direction { flags, .. }
            | MovementRequest::Point { flags, .. }
            | MovementRequest::Character { flags, .. } => flags & 3 != 0,
            MovementRequest::Attack { flags, .. } => {
                flags & 3 != 0 || collision_has_special_stop(self, id)
            }
        });
        let cached_floor_height = self.actors.get(id).and_then(|actor| {
            (actor.collision_present
                && actor.floor.last_height != crate::movement::FOLLOW_OFF_HEIGHT)
                .then_some(actor.floor.last_height)
        });
        let need_ground =
            need_lines || (movement.kind == MovementKind::Flying && cached_floor_height.is_none());
        let collision = self.battle_walk_collision(id)?;
        let ground = if need_ground {
            Some(PreparedFallGround::new(self, assets)?)
        } else {
            None
        };
        let forward = self
            .actors
            .get(id)
            .map(|actor| {
                // Obstacle steering's forward: conj(q) (0, 0, w, 0) q with the
                // handler quaternion and the model position's w lane, 1.0 for
                // a placed handler.
                crate::combat::movement::model_forward(
                    super::fall_control::handler_quaternion(actor),
                    1.0,
                )
            })
            .ok_or_else(|| invalid("movement actor absent"))?;
        let mut query = BattleMovementQuery {
            targets: self
                .battle
                .characters
                .iter()
                .filter(|c| self.actors.get(c.actor).is_some())
                .map(|c| {
                    (
                        c.actor,
                        MovementTarget {
                            position: c.position,
                            attached: true,
                            live: c.live(),
                            // The sucking test reads the target's own grab
                            // victim, not its grab owner.
                            holding_target: c.action.grab.is_some(),
                        },
                    )
                })
                .collect(),
            characters: self.battle_steering_characters()?,
            forward,
            collision,
            team: character.team,
            lines: Vec::new(),
            approach: None,
            cached_floor_height,
            ground: ground.map(RefCell::new),
        };
        if need_lines && let Some(ground) = &query.ground {
            query.lines = ground.borrow_mut().battle_lines()?;
        }
        if let Some(MovementRequest::Attack {
            target: target_id,
            attack,
            ..
        }) = movement.request
            && let Some(target) = query
                .targets
                .get(&target_id)
                .copied()
                .filter(|target| target.attached && target.live && !target.holding_target)
        {
            let (target_point, _) =
                self.battle_shortest_point(assets, target_id, character.position, 0x20)?;
            let (own_point, intersection) = if attack.class == 0 {
                self.battle_shortest_point(assets, id, target_point, 4)?
            } else {
                (character.position, target.position)
            };
            query.approach = Some(ApproachGeometry {
                target_point,
                own_point,
                intersection,
            });
        }
        let frame = movement.process(
            MovementFacts {
                owner: id,
                position: character.position,
                public_status: character.action.public_status(),
                // Flight uses the same own sucking predicate.
                holding_target: character.action.grab.is_some(),
                sync,
            },
            &query,
        )
        .map_err(|error| {
            invalid(&format!(
                "{error}; movement_owner={id:?} order={:?} selected_control={:#x} action_kind={} status={} action_phase={} target={:?} request={:?} approach={:?}",
                character.order, selected_control,
                character.action.kind, character.action.public_status(),
                character.action.attack_phase, character.target, movement.request, query.approach,
            ))
        })?;
        if let Some(ground) = query.ground {
            ground.into_inner().commit(self, id)?;
        }
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("movement plugin changed during preparation"))?;
        let fly_touch_ground = movement.is_flying().then_some(movement.frozen);
        plugin.movement = movement;
        plugin.approach_result = match frame.result {
            MovementResult::Moving => ApproachStatus::Moving,
            MovementResult::Arrived => ApproachStatus::Arrived,
            _ => ApproachStatus::Failed,
        };
        if let Some(touch_ground) = fly_touch_ground {
            self.battle_fly_ground_follow(assets, id, touch_ground)?;
        }
        if let Some(direction) = frame.desired_move {
            self.battle_move_direction(assets, id, direction, random)?;
        }
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) {
            if let Some([x, y, z]) = frame.set_position {
                actor.set_local_position(crate::placement::Vector3::new(x, y, z));
            } else if frame.position_delta != [0.0; 3] {
                // Height adjustment adds the delta to the character's
                // position differ in the model frame. Applying position here
                // bypasses the later Fall/Collision
                // owners, and incorrectly survives their differ replacement.
                if actor.animation.root_delta_world_space {
                    // Inverse of the handler matrix that reflection applies.
                    actor.animation.root_delta = crate::dynamics::transform_direction(
                        &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                        actor.animation.root_delta,
                    );
                }
                for (lane, delta) in actor
                    .animation
                    .root_delta
                    .iter_mut()
                    .zip(frame.position_delta)
                {
                    *lane += delta;
                }
                actor.animation.root_delta_world_space = false;
                actor.animation.root_delta_native_frame = true;
            }
        }
        Ok(())
    }

    /// The 2-D walk test, sharing the prepared floor cache and stored RLF
    /// group positions with the field/fall pipeline.
    pub(crate) fn battle_can_walk(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        point: [f32; 3],
    ) -> io::Result<bool> {
        let collision = self.battle_walk_collision(id)?;
        if collision.is_none() {
            return Ok(true);
        }
        let mut ground = PreparedFallGround::new(self, assets)?;
        ground.height(NativeQuad::from_f32([point[0], point[1], point[2], 1.0]))?;
        let payload = ground
            .query_state()
            .payload
            .ok_or_else(|| invalid("walk query omitted its native height result"))?;
        let lines = ground.battle_lines()?;
        let result = can_walk_2d(
            point,
            collision,
            WalkFloorFacts {
                bad_height: !payload.accepted(),
                flags: payload.words_1430_145f[0],
            },
            &lines,
        )?;
        ground.commit(self, id)?;
        Ok(result)
    }

    pub(crate) fn battle_control_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.battle_rotation_difference(id)?;
        if self
            .battle
            .plugins
            .get(&id)
            .is_some_and(|plugin| plugin.ids[0] == 0x104)
        {
            return self.battle_navigation_run_with_scripts(assets, id, sync, interpreter);
        }
        if self
            .battle
            .plugins
            .get(&id)
            .is_some_and(|plugin| plugin.ids[0] == 0x103)
        {
            return self.battle_escape_control_run(assets, id, sync, interpreter);
        }
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[0] != 0x101)
        {
            return Ok(());
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("pad battle character is absent"))?
            .clone();
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("selected battle control plugin was deleted"))?;
        let capabilities = character
            .action
            .capabilities(character.action_parameters(), &plugin.catalog);
        let weapon = self
            .battle
            .parameters
            .get(&id)
            .and_then(|parameters| parameters.equipment[0].map(|_| parameters.weapon_class));
        let formation = self
            .battle
            .formations
            .managers
            .iter()
            .find(|manager| manager.leader.actor == id && !manager.broken)
            .map_or(0, |manager| manager.id as u16);
        let look = [
            self.camera.target.x - self.camera.position.x,
            self.camera.target.y - self.camera.position.y,
            self.camera.target.z - self.camera.position.z,
        ];
        let mut pad = plugin
            .pad
            .clone()
            .ok_or_else(|| invalid("selected Pad control has no prepared state"))?;
        let mut fast = self.particles.random().parts().0;
        // Mod feature `kh2-combo`: Jack's face buttons are the KH2 layout's.
        let raw = self.battle.pad;
        let kh2 = self.kh2_combo_owner(id);
        let input = if kh2 {
            super::kh2_combo::radiata_pad(raw, self.kh2_reaction(id).is_some())
        } else {
            raw
        };
        let frame = pad.process(
            input,
            PadFacts {
                public_status: character.action.public_status(),
                effective_ailment: character.ailment,
                can_rotate: capabilities.can_rotate,
                can_first_attack: capabilities.can_first_attack,
                chain_number: character.action.chain_step,
                scripted_movement: plugin.movement.request.is_some(),
                volty_percent: character.volty.percent(),
                character_number: character.order.character,
                weapon_type: weapon,
                volty_skill: weapon
                    .is_some_and(|weapon| interpreter.flags.get(0x20a + u32::from(weapon))),
                can_use_item: ailment_can_item(character.ailment),
                active_formation: formation,
                camera_look: Some(look),
            },
            sync,
            &mut fast,
        )?;
        self.particles.random_mut().set_fast_state(fast);
        self.faces.set_fast_random_state(fast);
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("selected battle control plugin was deleted"))?
            .pad = Some(pad.clone());
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("selected battle control plugin was deleted"))?
            .struggle = frame.struggle;
        for _ in 0..frame.refusal_sounds {
            self.battle_control_sound(3);
        }
        if let Some(direction) = frame.movement {
            self.battle_move_direction(assets, id, direction, &mut interpreter.random)?;
        }
        if frame.unrequest_chain
            && let Some(character) = self.battle.character_mut(id)
        {
            character.action.chain_requested = false;
            character.action.chain_volty = false;
        }
        if let Some(direction) = frame.guard_facing {
            let speed = self
                .actors
                .get(id)
                .and_then(|actor| actor.default_rotation_speed);
            if let Some(actor) = self.actors.get_mut(id) {
                // The pad control looks at the camera-relative stick, whose Y
                // is zero.
                actor.rotate.set_chara_posture_smooth(look_at_posture([
                    direction[0],
                    0.0,
                    direction[2],
                ]));
                actor.rotate.set_speed_limit(-1.0, 0.0, speed);
            }
        }
        if frame.change_random_target {
            let candidates = self
                .battle_target_candidates(id, true)?
                .into_iter()
                .filter(|candidate| candidate.can_target)
                .map(|candidate| candidate.actor)
                .collect::<Vec<_>>();
            let ailment = self
                .battle
                .character(id)
                .ok_or_else(|| invalid("battle control character was deleted"))?
                .ailment;
            if let Some(target) = confusion_target(ailment, &candidates, &mut interpreter.random)? {
                self.battle
                    .character_mut(id)
                    .ok_or_else(|| invalid("battle control character was deleted"))?
                    .target = target;
            }
        }
        if kh2 {
            let raw = self.kh2_menu_run(assets, id, raw, interpreter)?;
            self.kh2_combo_buttons(assets, id, raw, frame.movement, &mut interpreter.random)?;
        }
        if let Some(action) = frame.action {
            match action {
                PadAction::BackStep => native_refusal(self.dispatch_battle_action(
                    assets,
                    id,
                    &mut interpreter.random,
                    |character, catalog, _| {
                        character.action.do_backstep(
                            character.target,
                            character.action_parameters(),
                            catalog,
                        )
                    },
                ))?,
                PadAction::Forward => {
                    // Stick flick is the same -1 variant preparation, but the
                    // forward step receives magnitude 1 even with a zero stick.
                    let character = self
                        .battle
                        .character(id)
                        .ok_or_else(|| invalid("battle control character was deleted"))?;
                    let attrs = self
                        .battle
                        .plugins
                        .get(&id)
                        .ok_or_else(|| invalid("selected battle control plugin was deleted"))?
                        .move_variant_attributes;
                    if let Some(motion) = movement_motion(
                        [0.0, 0.0, 1.0],
                        character.ailment,
                        attrs,
                        character.controlled_hero,
                        character.revisions.move_speed,
                    ) {
                        native_refusal(self.dispatch_battle_action(
                            assets,
                            id,
                            &mut interpreter.random,
                            |character, catalog, _| {
                                character.action.do_forward(
                                    3u8.wrapping_add(50 * motion.variant),
                                    motion.rate,
                                    true,
                                    character.action_parameters(),
                                    catalog,
                                )
                            },
                        ))?;
                    }
                }
                PadAction::Guard { initial } => native_refusal(self.dispatch_battle_action(
                    assets,
                    id,
                    &mut interpreter.random,
                    |character, catalog, _| {
                        character
                            .action
                            .do_guard(initial, character.action_parameters(), catalog)
                    },
                ))?,
                PadAction::ComboAttack => native_refusal(self.dispatch_battle_action(
                    assets,
                    id,
                    &mut interpreter.random,
                    |character, catalog, _| {
                        character.action.do_attack(
                            AttackRequest::NextCombo,
                            character.target,
                            character.action_parameters(),
                            catalog,
                        )
                    },
                ))?,
                PadAction::VoltyAttack => native_refusal(self.dispatch_battle_action(
                    assets,
                    id,
                    &mut interpreter.random,
                    |character, catalog, _| {
                        character.action.do_attack(
                            AttackRequest::VoltyAttack,
                            character.target,
                            character.action_parameters(),
                            catalog,
                        )
                    },
                ))?,
                PadAction::VoltyBreak => {
                    self.battle_start_volty(assets, interpreter, id)?;
                }
                PadAction::Camp => {
                    self.battle_start_camp(assets, interpreter)?;
                }
                PadAction::ItemTacticsMenu => self.battle_tactics_command(assets, true, 0, sync)?,
                PadAction::FormationMenu => self.battle_tactics_command(assets, false, 0, sync)?,
            }
        }
        self.battle_control_get_up(assets, id, &mut interpreter.random)?;
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("battle control character was deleted"))?;
        let facts = TargetFacts {
            owner: id,
            current_target: character.target,
            current_live: character
                .target
                .and_then(|target| self.battle.character(target))
                .is_some_and(|target| target.live()),
            position: character.position,
            facing_yaw: search_target_facing(self.actors.get(id)),
            public_status: character.action.public_status(),
        };
        let candidates = self.battle_target_candidates(id, false)?;
        // Reload the pad after a control-switching action, preserving
        // updates made by the plugin owner before the target search.
        if let Some(current) = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.pad.as_ref())
        {
            pad = current.clone();
        }
        let target = pad.finish_input(input.pressed, facts, &candidates, sync)?;
        let body_delta = pad.body_feedback_tick(sync)?;
        self.battle
            .character_mut(id)
            .ok_or_else(|| invalid("battle control character was deleted"))?
            .target = target.target;
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("selected battle control plugin was deleted"))?
            .pad = Some(pad.clone());
        self.battle_body_feedback(id, body_delta)?;
        if target.target_sound {
            self.battle_control_sound(0x0c);
        }
        for _ in 0..target.refusal_sounds {
            self.battle_control_sound(3);
        }
        if let Some(locked) = target.lock_changed {
            self.battle_set_attack_lock(
                assets,
                Some(&mut *interpreter),
                target.target,
                locked,
                true,
            )?;
        }
        if frame.camera_enabled {
            let input = if kh2 {
                super::kh2_combo::kh2_menu::camera_pad(raw, input)
            } else {
                input
            };
            self.battle_player_camera_run(id, input, sync, pad.locked)?;
        }
        Ok(())
    }

    fn battle_control_get_up(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if self
            .battle
            .character(id)
            .is_some_and(|character| character.action.public_status() == 10)
        {
            native_refusal(self.dispatch_battle_action(
                assets,
                id,
                random,
                |character, catalog, _| {
                    character
                        .action
                        .do_get_up(character.action_parameters(), catalog)
                },
            ))?;
        }
        Ok(())
    }

    fn battle_escape_control_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("escape character absent"))?
            .clone();
        let mut escape = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| invalid("selected Escape control plugin is absent"))?
            .escape
            .clone()
            .ok_or_else(|| invalid("selected Escape control has no prepared state"))?;
        let nearest = if escape.phase() == 0 {
            // Escape calls the active action's escape hook before choosing a
            // direction. The standard action sets its flag bit 1 there; the
            // base action's hook is a no-op.
            if self.battle.plugins[&id].ids[2] == 0x301 {
                self.battle
                    .character_mut(id)
                    .unwrap()
                    .action
                    .status_invincibility |= 2;
            }
            self.battle_nearest_landscape(assets, id, character.position)?
        } else {
            None
        };
        let frame = escape.process(
            character.position,
            character.yaw,
            nearest,
            character.action.public_status(),
            sync,
        )?;
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| invalid("selected battle control plugin was deleted"))?
            .escape = Some(escape);
        if let Some(yaw) = frame.direction {
            self.battle_start_movement(
                id,
                MovementRequest::Direction {
                    mode: -1,
                    magnitude: 1.0,
                    yaw,
                    flags: 1,
                },
            )?;
        }
        self.battle
            .character_mut(id)
            .ok_or_else(|| invalid("battle control character was deleted"))?
            .escaped = frame.escaped;
        self.battle_control_get_up(assets, id, &mut interpreter.random)
    }

    fn battle_target_candidates(
        &self,
        id: ActorId,
        confused: bool,
    ) -> io::Result<Vec<TargetCandidate>> {
        let own = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("target search owner absent"))?;
        Ok(self
            .battle
            .characters
            .iter()
            .map(|character| TargetCandidate {
                actor: character.actor,
                position: character.position,
                can_target: character.attach_status >= 4
                    && character.live()
                    && character.action.grab.is_none()
                    && character.targetable()
                    && character.actor != id
                    && (confused || own.team == 15 || character.team != own.team),
            })
            .collect())
    }

    fn battle_player_camera_run(
        &mut self,
        id: ActorId,
        input: crate::pad::Ps2PadState,
        sync: f32,
        locked: bool,
    ) -> io::Result<()> {
        let chain = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("hit camera character absent"))?
            .action
            .chain_step;
        // Mod feature `kh2-combo`: a KH2 string does not pull the camera in.
        // With no chain the hit camera keeps its level at rest (and lets go of
        // one it held).
        let chain = if self.kh2_combo_owner(id) { 0 } else { chain };
        let hit = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.pad.as_mut())
            .map(|pad| pad.hit_camera_tick(chain, sync))
            .transpose()?
            .flatten();
        if let Some(hit) = hit {
            use crate::camera_runtime::{MoveFlags, MoveKind};
            self.camera_system.system.move_camera_etc2(
                MoveKind::Scale254,
                MoveFlags(2),
                -1.0,
                hit.scale,
                hit.frames,
            );
            let current = self.camera_system.system.capture().offset_20;
            self.camera_system.system.set_capture_offset_over_time(
                [current[0], current[1], hit.offset_z],
                hit.frames,
                true,
            )?;
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| invalid("camera player absent"))?;
        let mode = self
            .session_seed
            .as_ref()
            .ok_or_else(|| unsupported("battle camera config source absent"))?
            .state
            .config
            .bytes()[0]
            >> 6;
        let player_yaw = self.actors.get(id).map(|actor| {
            if !actor.data_attached {
                // The field character exists, but its model is null.
                return battle_camera_player_yaw([0.0, 0.0, 1.0]);
            }
            let posture = actor.local_posture();
            let quaternion = if actor.rotate.current == posture {
                actor.rotate.current_quaternion()
            } else {
                // Direct placement writes predate/override a Rotate owner.
                crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
            };
            let [x, y, z, w] = quaternion;
            // The quaternion's look-at vector, not an Euler yaw shortcut.
            battle_camera_player_yaw([
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ])
        });
        let look_at = self.camera_system.system.target().world_position();
        let target_yaw = character
            .target
            .and_then(|target| self.actors.get(target))
            .and_then(|target| {
                let position = if target.data_attached {
                    target.placement.position.as_array()
                } else {
                    // A null model gives a zero quad.
                    [0.0; 3]
                };
                battle_camera_target_yaw(look_at, position)
            });
        let orbit = &self.camera_system.system.orbit;
        let facts = CameraFacts {
            yaw: orbit.yaw,
            pending_yaw: orbit.pending_yaw(),
            rotating: orbit.velocity != 0.0,
            locked,
            mode,
            player_yaw,
            target_yaw,
        };
        let Some(camera) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.camera.as_mut())
        else {
            return Ok(());
        };
        let effects = camera.process(input, facts, sync)?;
        let orbit = &mut self.camera_system.system.orbit;
        for effect in effects {
            match effect {
                CameraEffect::Snap { yaw } => {
                    orbit.clear_pending_yaw();
                    orbit.set_yaw(yaw, 0);
                }
                CameraEffect::Rotate {
                    yaw,
                    max_speed,
                    stored_acceleration,
                    request_acceleration,
                } => {
                    orbit.limits = [max_speed, -max_speed, stored_acceleration];
                    orbit.set_rotate(yaw, request_acceleration);
                }
                CameraEffect::Orbit {
                    delta,
                    max_speed,
                    stored_acceleration,
                } => {
                    orbit.clear_pending_yaw();
                    orbit.limits = [max_speed, -max_speed, stored_acceleration];
                    orbit.add_acceleration_reset_direction(delta);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn battle_control_sound(&mut self, id: u32) {
        self.push_audio_request(super::audio::AudioRequestKind::SePlay {
            bank: 0,
            id,
            packed: 0x5000_0000,
            positional: false,
            in_world: false,
            spatial: None,
            params: super::audio::SeParams {
                p5: 0,
                p6: 112,
                p7: 64,
                p8: 0,
            },
        });
    }
}

/// A quaternion look-at with roll 0: a vector look-at from the origin, then
/// Euler. A direction with x*x and z*z both zero pitches by -/+pi/2 (by the
/// sign of y, `c.lt.s`) with yaw 0; otherwise pitch atan2f(-y, sqrt.s(x*x +
/// z*z)) and yaw atan2f(x, z).
fn look_at_posture(direction: [f32; 3]) -> Posture {
    use crate::fall_control::ee;
    let x = ee::sub(direction[0], 0.0);
    let y = ee::sub(direction[1], 0.0);
    let z = ee::sub(direction[2], 0.0);
    let xx = ee::mul(x, x);
    let zz = ee::mul(z, z);
    let (pitch, yaw) = if ee::eq(0.0, xx) && ee::eq(0.0, zz) {
        let half = f32::from_bits(0x3fc9_0fdb);
        (if ee::lt(y, 0.0) { half } else { ee::neg(half) }, 0.0)
    } else {
        (
            super::fall_ground::atan2f(ee::neg(y), ee::sqrt(ee::add(xx, zz))),
            super::fall_ground::atan2f(x, z),
        )
    };
    Posture {
        pitch,
        yaw,
        roll: 0.0,
    }
}

/// The target search's facing: the model's look-at vector, or (0, 0, 1) for a
/// null model, then atan2f(x, z), with y in
/// place of z when z is zero.
fn search_target_facing(actor: Option<&crate::actors::Actor>) -> f32 {
    use crate::fall_control::ee;
    let look = match actor {
        Some(actor) if actor.data_attached => {
            let posture = actor.local_posture();
            let quaternion = if actor.rotate.current == posture {
                actor.rotate.current_quaternion()
            } else {
                crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
            };
            let [x, y, z, w] = quaternion;
            // Same look-at vector form as the player angle above.
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ]
        }
        _ => [0.0, 0.0, 1.0],
    };
    let denominator = if ee::eq(look[2], 0.0) {
        look[1]
    } else {
        look[2]
    };
    super::fall_ground::atan2f(look[0], denominator)
}

/// The direction difference: atan2f of the `sub.s` deltas, fmodf of
/// both angles by 2pi with `add.s` 2pi below zero, the `sub.s` difference,
/// `sub.s` 2pi - d above pi, and the absolute value.
fn direction_difference(own: [f32; 2], target: [f32; 2], yaw: f32) -> f32 {
    use super::fall_ground::{atan2f, fmodf};
    use crate::fall_control::ee;
    let tau = f32::from_bits(0x40c9_0fdb);
    let wrap = |angle: f32| {
        let value = fmodf(angle, tau);
        if ee::lt(value, 0.0) {
            ee::add(value, tau)
        } else {
            value
        }
    };
    let bearing = wrap(atan2f(
        ee::sub(target[0], own[0]),
        ee::sub(target[1], own[1]),
    ));
    let yaw = wrap(yaw);
    let mut difference = ee::sub(yaw, bearing);
    if ee::lt(difference, 0.0) {
        difference = ee::sub(bearing, yaw);
    }
    if ee::lt(f32::from_bits(0x4049_0fdb), difference) {
        difference = ee::sub(tau, difference);
    }
    f32::from_bits(difference.to_bits() & 0x7fff_ffff)
}

/// The player angle uses the object's quaternion forward axis. The orbit eye
/// lies on +sin/+cos, so both follow policies add pi: atan2f, then `add.s`
/// pi + angle.
fn battle_camera_player_yaw(look: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    let denominator = if ee::eq(look[2], 0.0) {
        look[1]
    } else {
        look[2]
    };
    ee::add(
        f32::from_bits(0x4049_0fdb),
        super::fall_ground::atan2f(look[0], denominator),
    )
}

/// The target angle measures from the camera target's WORLD translation, not
/// from the player's local position. Distances below 1 fail.
/// `sub.s` deltas, Y zeroed, VU0 (x*x + 0) + z*z and VSQRT, `c.lt.s`
/// against 1, then atan2f and `add.s` pi.
fn battle_camera_target_yaw(look_at: [f32; 3], target: [f32; 3]) -> Option<f32> {
    use crate::fall_control::ee;
    let dx = ee::sub(target[0], look_at[0]);
    let dz = ee::sub(target[2], look_at[2]);
    let length = crate::vu0::length([dx, 0.0, dz]);
    (!ee::lt(length, 1.0)).then(|| {
        ee::add(
            f32::from_bits(0x4049_0fdb),
            super::fall_ground::atan2f(dx, dz),
        )
    })
}

fn collision_has_special_stop(world: &World, id: ActorId) -> bool {
    world
        .actors
        .get(id)
        .is_some_and(|actor| actor.collision_present && actor.floor.attribute & 8 != 0)
}
fn native_refusal(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        value => value,
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_control/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/battle_control/flight.rs"]
mod flight_tests;
