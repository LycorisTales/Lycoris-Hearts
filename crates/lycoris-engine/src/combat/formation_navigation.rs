//! USA Formation104 summon and navigator state (3A1CF0, 3CC050).
//! Requests run synchronously against factual character and terrain owners.

use super::formation_actions::{
    FormationActionCommand, FormationActionHost, WaveSummonStage, WaveSummonState,
};
use crate::{
    actors::{ACTOR_SLOTS, ActorId},
    camera_runtime::{ControlPoint, Controller, calc_tangent_vector},
    fall_control::ee,
};
use std::{collections::BTreeMap, io, mem::size_of};

/// An owned bound for one generic and one Wave summon per actor slot.
pub const MAX_FORMATION_HERMITE: usize = ACTOR_SLOTS * 2;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationHermitePool {
    next: u32,
    controllers: BTreeMap<u32, Option<Controller>>,
}

impl Default for FormationHermitePool {
    fn default() -> Self {
        Self {
            next: 1,
            controllers: BTreeMap::new(),
        }
    }
}

impl FormationHermitePool {
    pub fn allocate(&mut self) -> io::Result<Option<u32>> {
        if self.controllers.len() >= MAX_FORMATION_HERMITE {
            return Ok(None);
        }
        // Never alias a live controller when the serial wraps.
        for _ in 0..=MAX_FORMATION_HERMITE {
            let id = self.next;
            self.next = self.next.wrapping_add(1).max(1);
            if let std::collections::btree_map::Entry::Vacant(entry) = self.controllers.entry(id) {
                entry.insert(None);
                return Ok(Some(id));
            }
        }
        Err(invalid("formation Hermite handle search exhausted"))
    }

    pub fn configure(&mut self, id: u32, times: [f32; 3], values: [[f32; 3]; 3]) -> io::Result<()> {
        if times.iter().any(|value| !value.is_finite())
            || times.windows(2).any(|pair| pair[0] > pair[1])
            || values.iter().flatten().any(|value| !value.is_finite())
        {
            return Err(invalid("invalid formation Hermite keys"));
        }
        let slot = self
            .controllers
            .get_mut(&id)
            .ok_or_else(|| invalid("formation Hermite owner is absent"))?;
        let mut points: Vec<_> = times
            .into_iter()
            .zip(values)
            .map(|(time, value)| ControlPoint::new(time, value))
            .collect();
        calc_tangent_vector(&mut points, true, true);
        *slot = Some(Controller::new(false, 3, points)?);
        Ok(())
    }

    /// USA grab394C80 initializes two keys with null tangents and calls
    /// CalculateTangent(0). The vector helper leaves two-key tangents zero.
    pub fn configure_two(
        &mut self,
        id: u32,
        times: [f32; 2],
        values: [[f32; 3]; 2],
    ) -> io::Result<()> {
        if times.iter().any(|value| !value.is_finite())
            || times[0] > times[1]
            || values.iter().flatten().any(|value| !value.is_finite())
        {
            return Err(invalid("invalid grab Hermite keys"));
        }
        let slot = self
            .controllers
            .get_mut(&id)
            .ok_or_else(|| invalid("grab Hermite owner is absent"))?;
        let mut points: Vec<_> = times
            .into_iter()
            .zip(values)
            .map(|(time, value)| ControlPoint::new(time, value))
            .collect();
        calc_tangent_vector(&mut points, false, false);
        *slot = Some(Controller::new(false, 3, points)?);
        Ok(())
    }

    pub fn sample(&self, id: u32, time: f32) -> io::Result<[f32; 3]> {
        if !time.is_finite() {
            return Err(invalid("invalid formation Hermite sample time"));
        }
        let controller = self
            .controllers
            .get(&id)
            .and_then(Option::as_ref)
            .ok_or_else(|| invalid("formation Hermite keys are absent"))?;
        let value = controller.value(time);
        if value.iter().any(|value| !value.is_finite()) {
            return Err(invalid("formation Hermite sample is nonfinite"));
        }
        Ok(value)
    }

    pub fn release(&mut self, id: u32) -> io::Result<()> {
        self.controllers
            .remove(&id)
            .ok_or_else(|| invalid("formation Hermite owner is absent"))?;
        Ok(())
    }

    pub fn retained_bytes(&self) -> usize {
        self.controllers.len() * size_of::<(u32, Option<Controller>)>()
            + self
                .controllers
                .values()
                .flatten()
                .map(|value| std::mem::size_of_val(value.points()))
                .sum::<usize>()
    }

    pub fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        fold(self.next);
        fold(self.controllers.len() as u32);
        for (&id, controller) in &self.controllers {
            fold(id);
            fold(u32::from(controller.is_some()));
            if let Some(controller) = controller {
                for point in controller.points() {
                    fold(point.frame.to_bits());
                    for value in point
                        .value
                        .into_iter()
                        .chain(point.tangent_in)
                        .chain(point.tangent_out)
                    {
                        fold(value.to_bits());
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FormationControlStage {
    Summoning,
    Starting,
    Running,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationNavigation {
    pub actor: ActorId,
    pub leader: ActorId,
    pub slot: u8,
    pub formation_id: u8,
    pub stage: FormationControlStage,
    pub summon: WaveSummonState,
    pub state: u8,
    pub pending: u8,
    pub move_mode: i32,
    pub move_flags: u32,
    pub animation_rate: f32,
    pub dist_per_time: f32,
    pub saved_suitable_distance: Option<f32>,
    pub pause_mask: u8,
    pub obstacle: u8,
    pub backstep_latched: bool,
    pub removed: bool,
    pub held: bool,
    pub changed: bool,
    pub held_offset: [f32; 3],
    pub held_direction: f32,
    pub circle_moving: bool,
    pub circle_range: f32,
    pub sweat_carry: f32,
    pub sweat: Option<u32>,
    pub effect: Option<u32>,
    pub lines: [Option<u32>; 2],
    pub target: Option<ActorId>,
    pub wide_wait: u8,
    pub sync_latched: bool,
    pub rotate_phase: u8,
    pub side_offset: [f32; 3],
    pub torpedo: Option<ActorId>,
    pub explosions: [Option<ActorId>; 8],
    pub contacts: u32,
    pub exploded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NavigatorEffectKind {
    RunLine,
    Sweat,
    AttackRun,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NavigatorActorFacts {
    pub position: [f32; 3],
    pub yaw: f32,
    pub radius: f32,
    pub status: u8,
    pub displacement: [f32; 3],
    pub suitable_distance: f32,
    pub speed_bonus: i16,
    pub held: bool,
    pub touching_wall: bool,
    pub fall_state: u8,
    pub target: Option<ActorId>,
    pub chain: u8,
    pub combo_accept: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NavigatorCollisionFacts {
    pub actor: ActorId,
    pub position: [f32; 3],
    pub radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NavigatorManagerFacts {
    pub members: [Option<ActorId>; 4],
    pub surround_besiege: bool,
    pub rush_active: bool,
    pub ready: [bool; 4],
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum NavigationCommand {
    Target {
        actor: ActorId,
        target: Option<ActorId>,
    },
    MovePoint {
        actor: ActorId,
        point: [f32; 3],
        mode: i32,
        magnitude: f32,
        flags: u32,
    },
    MoveCharacter {
        actor: ActorId,
        target: ActorId,
        mode: i32,
        magnitude: f32,
        flags: u32,
    },
    SuitableDistance {
        actor: ActorId,
        distance: f32,
    },
    ProhibitGuard {
        actor: ActorId,
        value: bool,
    },
    Guard {
        actor: ActorId,
    },
    Backstep {
        actor: ActorId,
    },
    GetUp {
        actor: ActorId,
    },
    RotateCharacter {
        actor: ActorId,
        target: ActorId,
    },
    Ready {
        leader: ActorId,
        slot: u8,
        value: bool,
    },
    StandPoint {
        leader: ActorId,
        slot: u8,
        point: Option<[f32; 3]>,
    },
    SummonFinished {
        leader: ActorId,
    },
    Leave {
        actor: ActorId,
        leader: ActorId,
    },
    EffectCreate {
        kind: NavigatorEffectKind,
        actor: ActorId,
        other: Option<ActorId>,
    },
    EffectDelete {
        effect: u32,
    },
    SweatPulse {
        actor: ActorId,
    },
    Jump {
        actor: ActorId,
        yaw: f32,
    },
    TorpedoCreate {
        actor: ActorId,
    },
    TorpedoDelete {
        effect: ActorId,
    },
    ExplosionCreate {
        actor: ActorId,
        point: Option<[f32; 3]>,
    },
    ClearExplosionDamage {
        effect: ActorId,
    },
    SpoilHp {
        actor: ActorId,
        amount: i32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum NavigationReply {
    None,
    Effect(Option<u32>),
    Actor(Option<ActorId>),
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NavigatorExplosionFacts {
    pub contacts: u32,
    pub point: [f32; 3],
    pub damage: i32,
}

pub trait FormationNavigationHost: FormationActionHost {
    fn navigator_actor(&self, actor: ActorId) -> io::Result<NavigatorActorFacts>;
    fn manager(&self, leader: ActorId) -> io::Result<NavigatorManagerFacts>;
    /// Source subclass regulation point and direction, before the Hold wrapper.
    fn regulation(&self, navigation: &FormationNavigation) -> io::Result<([f32; 3], f32)>;
    fn can_walk(&mut self, actor: ActorId, point: [f32; 3]) -> io::Result<bool>;
    /// Native SieveByTeam order, including the owner when it qualifies.
    fn team_collisions(&self, actor: ActorId) -> io::Result<Vec<NavigatorCollisionFacts>>;
    /// Native SieveForNormalEnemy order.
    fn normal_enemies(&self, actor: ActorId) -> io::Result<Vec<NavigatorCollisionFacts>>;
    fn first_formation_attack(&mut self, actor: ActorId) -> io::Result<Option<i16>>;
    fn explosion(&self, effect: ActorId) -> io::Result<NavigatorExplosionFacts>;
    fn execute_navigation(&mut self, command: NavigationCommand) -> io::Result<NavigationReply>;
}

impl FormationNavigation {
    pub fn new(actor: ActorId, leader: ActorId, slot: u8, formation_id: u8) -> io::Result<Self> {
        if slot > 3 || !(1..=10).contains(&formation_id) {
            return Err(invalid("invalid formation navigator type or slot"));
        }
        Ok(Self {
            actor,
            leader,
            slot,
            formation_id,
            stage: FormationControlStage::Summoning,
            summon: WaveSummonState::default(),
            state: 0xfe,
            pending: 0xff,
            move_mode: 0,
            move_flags: 0xb,
            animation_rate: 1.0,
            dist_per_time: 0.0,
            saved_suitable_distance: None,
            pause_mask: 0,
            obstacle: 0,
            backstep_latched: false,
            removed: false,
            held: false,
            changed: false,
            held_offset: [0.0; 3],
            held_direction: 0.0,
            circle_moving: false,
            circle_range: 500.0,
            sweat_carry: 0.0,
            sweat: None,
            effect: None,
            lines: [None; 2],
            target: None,
            wide_wait: 0,
            sync_latched: false,
            rotate_phase: 0,
            side_offset: [0.0; 3],
            torpedo: None,
            explosions: [None; 8],
            contacts: 0,
            exploded: false,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }

    /// Initialize enters Idle before a generic summon is created (3CC760).
    pub fn initialize(
        &mut self,
        host: &mut impl FormationNavigationHost,
        dist_per_time: f32,
    ) -> io::Result<()> {
        if !dist_per_time.is_finite() || dist_per_time < 0.0 {
            return Err(invalid("invalid navigator MoveBox speed"));
        }
        self.circle_range = if self.formation_id == 2 { 800.0 } else { 500.0 };
        self.dist_per_time = dist_per_time;
        self.request_state(0, host)?;
        self.check_state_change(host)
    }

    pub fn tick(&mut self, host: &mut impl FormationNavigationHost, sync: f32) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("invalid formation control sync count"));
        }
        if self.stage == FormationControlStage::Summoning {
            if self.summon.stage == WaveSummonStage::Delayed {
                self.summon.target = self.regulation(host)?.0;
            }
            self.summon.tick(self.actor, host, sync)?;
            if self.summon.stage != WaveSummonStage::Finished {
                return self.get_up(host);
            }
            nav_emit(
                host,
                NavigationCommand::SummonFinished {
                    leader: self.leader,
                },
            )?;
            self.stage = FormationControlStage::Starting;
        }
        if self.stage == FormationControlStage::Starting {
            self.saved_suitable_distance =
                Some(host.navigator_actor(self.actor)?.suitable_distance);
            nav_emit(
                host,
                NavigationCommand::SuitableDistance {
                    actor: self.actor,
                    distance: 0.0,
                },
            )?;
            self.start_lines(host)?;
            self.stage = FormationControlStage::Running;
        }
        if self.pause_mask == 0 {
            self.process(host, sync)?;
            if self.removed {
                nav_emit(
                    host,
                    NavigationCommand::Leave {
                        actor: self.actor,
                        leader: self.leader,
                    },
                )?;
                return Ok(());
            }
        }
        self.get_up(host)
    }

    fn get_up(&self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        if host.navigator_actor(self.actor)?.status == 10 {
            nav_emit(host, NavigationCommand::GetUp { actor: self.actor })?;
        }
        Ok(())
    }

    pub fn regulation(&self, host: &impl FormationNavigationHost) -> io::Result<([f32; 3], f32)> {
        let own = host.navigator_actor(self.actor)?;
        let (mut point, direction) = if self.held {
            let leader = host.navigator_actor(self.leader)?;
            (
                std::array::from_fn(|axis| leader.position[axis] + self.held_offset[axis]),
                self.held_direction,
            )
        } else {
            host.regulation(self)?
        };
        point[1] = own.position[1];
        if point.iter().any(|value| !value.is_finite()) || !direction.is_finite() {
            return Err(invalid("invalid formation regulation pose"));
        }
        Ok((point, direction))
    }

    pub fn request_state(
        &mut self,
        requested: u8,
        host: &impl FormationNavigationHost,
    ) -> io::Result<bool> {
        if requested == 5 {
            match self.formation_id {
                2 if self.sync_latched => return Ok(false),
                2 if !host.manager(self.leader)?.surround_besiege => {
                    self.sync_latched = true;
                    return Ok(false);
                }
                3 | 6
                    if matches!(self.state, 1 | 2)
                        && !self.arrived(self.regulation(host)?.0, 50.0, host)? =>
                {
                    return Ok(false);
                }
                4 | 9 if !matches!(self.state, 0 | 2) => return Ok(false),
                8 if !matches!(self.state, 0 | 2) => return Ok(false),
                10 if host.navigator_actor(self.actor)?.target.is_none() => return Ok(false),
                _ => {}
            }
        }
        if requested < 10
            && (self.pending != 0xff || !self.has_state(requested) || self.state == requested)
        {
            return Ok(false);
        }
        self.pending = requested;
        Ok(true)
    }

    fn has_state(&self, state: u8) -> bool {
        let maximum = match self.formation_id {
            1 | 8 => 6,
            5 | 7 => 4,
            10 => 7,
            _ => 5,
        };
        state <= maximum
    }

    pub fn check_state_change(
        &mut self,
        host: &mut impl FormationNavigationHost,
    ) -> io::Result<()> {
        self.changed = false;
        if self.pending == 0xff {
            return Ok(());
        }
        if self.state != 0xfe {
            self.exit_state(self.state, host)?;
        }
        if self.pending != 0xfe {
            if !self.has_state(self.pending) {
                return Err(invalid("navigator pending state is not allocated"));
            }
            self.enter_state(self.pending, host)?;
        }
        self.state = self.pending;
        self.pending = 0xff;
        self.changed = true;
        Ok(())
    }

    pub fn arrived(
        &self,
        point: [f32; 3],
        range: f32,
        host: &impl FormationNavigationHost,
    ) -> io::Result<bool> {
        // IsArrived 3CB960..3CBA10: `sqrt.s` XZ distance `sub.s` range, VU0
        // length of the move displacement, arrived unless 1.5 * that is
        // `c.lt.s` below the distance.
        let own = host.navigator_actor(self.actor)?;
        Ok(!ee::lt(
            ee::mul(1.5, length(own.displacement)),
            ee::sub(horizontal_distance(own.position, point), range),
        ))
    }

    fn cannot_move(
        &mut self,
        point: [f32; 3],
        allow_wall_check: bool,
        host: &mut impl FormationNavigationHost,
    ) -> io::Result<bool> {
        let own = host.navigator_actor(self.actor)?;
        if !host.can_walk(self.actor, point)? && (!allow_wall_check || own.touching_wall) {
            self.obstacle = 1;
            return Ok(true);
        }
        let collisions = host.team_collisions(self.actor)?;
        if collisions.len() > ACTOR_SLOTS {
            return Err(invalid("navigator team sieve exceeds actor slots"));
        }
        for other in collisions {
            let radius = own.radius + other.radius + 10.0;
            if horizontal_distance(other.position, point) <= radius
                && (!allow_wall_check || horizontal_distance(other.position, own.position) < radius)
            {
                self.obstacle = 2;
                return Ok(true);
            }
        }
        self.obstacle = 0;
        Ok(false)
    }

    pub fn adjust_animation_speed(
        &mut self,
        point: [f32; 3],
        host: &impl FormationNavigationHost,
        sync: f32,
    ) -> io::Result<()> {
        let own = host.navigator_actor(self.actor)?;
        // AdjustAnimationSpeed 3CB8C8..3CB934: VU0 length of own - point,
        // d * (0.1 / rate) / distance-per-time (`div.s`, `mul.s`, `div.s`,
        // so a zero divisor gives +/-Fmax), `max.s` 0.5, `min.s` 3.
        let distance = length(std::array::from_fn(|axis| {
            ee::sub(own.position[axis], point[axis])
        }));
        let desired = ee::div(
            ee::mul(
                distance,
                ee::div(f32::from_bits(0x3dcc_cccd), self.animation_rate),
            ),
            self.dist_per_time,
        );
        let desired = ee::max(desired, 0.5);
        let desired = if ee::lt(3.0, desired) { 3.0 } else { desired };
        let desired = invalidate_speed(desired, own.speed_bonus);
        let delta = desired - self.animation_rate;
        self.animation_rate += delta
            .max(f32::from_bits(0xbda3_d70a) * sync)
            .min(f32::from_bits(0x3cf5_c28f) * sync);
        if !self.animation_rate.is_finite() {
            return Err(invalid("navigator animation rate became nonfinite"));
        }
        Ok(())
    }

    fn move_point(
        &self,
        point: [f32; 3],
        host: &mut impl FormationNavigationHost,
    ) -> io::Result<()> {
        nav_emit(
            host,
            NavigationCommand::MovePoint {
                actor: self.actor,
                point,
                mode: self.move_mode,
                magnitude: self.animation_rate,
                flags: self.move_flags,
            },
        )
    }
    fn stop(&self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        action_emit(host, FormationActionCommand::MoveStop { actor: self.actor })?;
        action_emit(
            host,
            FormationActionCommand::StopRotation { actor: self.actor },
        )
    }
    fn face(
        &self,
        target: Option<ActorId>,
        host: &mut impl FormationNavigationHost,
    ) -> io::Result<()> {
        action_emit(host, FormationActionCommand::MoveStop { actor: self.actor })?;
        if let Some(target) = target {
            nav_emit(
                host,
                NavigationCommand::RotateCharacter {
                    actor: self.actor,
                    target,
                },
            )
        } else {
            action_emit(
                host,
                FormationActionCommand::RotateTo {
                    actor: self.actor,
                    yaw: self.regulation(host)?.1,
                    force: false,
                },
            )
        }
    }

    fn enter_state(
        &mut self,
        state: u8,
        host: &mut impl FormationNavigationHost,
    ) -> io::Result<()> {
        match state {
            0 => {
                nav_emit(
                    host,
                    NavigationCommand::ProhibitGuard {
                        actor: self.actor,
                        value: false,
                    },
                )?;
                if self.formation_id == 5 {
                    nav_emit(
                        host,
                        NavigationCommand::Ready {
                            leader: self.leader,
                            slot: self.slot,
                            value: true,
                        },
                    )?;
                }
            }
            2 => self.circle_moving = false,
            4 => {
                nav_emit(host, NavigationCommand::Backstep { actor: self.actor })?;
                self.backstep_latched = true;
            }
            5 if self.formation_id == 1 => {
                self.animation_rate =
                    invalidate_speed(3.0, host.navigator_actor(self.actor)?.speed_bonus)
            }
            5 if self.formation_id == 8 => self.rotate_phase = 0,
            5 if self.formation_id == 10 => self.enter_side(host)?,
            6 if self.formation_id == 8 => {
                nav_emit(
                    host,
                    NavigationCommand::Jump {
                        actor: self.actor,
                        yaw: self.regulation(host)?.1,
                    },
                )?;
                self.delete_torpedo(host, false)?;
                self.torpedo =
                    actor_reply(host, NavigationCommand::TorpedoCreate { actor: self.actor })?;
            }
            5 | 6 => {
                if let Some(first) = host.first_formation_attack(self.actor)? {
                    let target = host.navigator_actor(self.actor)?.target;
                    if first == -2 {
                        action_emit(
                            host,
                            FormationActionCommand::MagicCharge {
                                actor: self.actor,
                                kind: 1,
                                target,
                            },
                        )?;
                    } else {
                        action_emit(
                            host,
                            FormationActionCommand::Attack {
                                actor: self.actor,
                                attack: first,
                                target,
                            },
                        )?;
                    }
                }
                if matches!(self.formation_id, 3 | 6) {
                    action_emit(
                        host,
                        FormationActionCommand::RotateTo {
                            actor: self.actor,
                            yaw: self.regulation(host)?.1,
                            force: true,
                        },
                    )?;
                }
                if self.formation_id == 6 {
                    self.wide_wait = 5;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn exit_state(&mut self, state: u8, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        match state {
            0 => {
                nav_emit(
                    host,
                    NavigationCommand::ProhibitGuard {
                        actor: self.actor,
                        value: true,
                    },
                )?;
                if self.formation_id == 5 {
                    nav_emit(
                        host,
                        NavigationCommand::Ready {
                            leader: self.leader,
                            slot: self.slot,
                            value: false,
                        },
                    )?;
                }
            }
            1 | 2 | 7 => {
                self.stop(host)?;
                self.animation_rate = 1.0;
                if state == 1 && self.formation_id == 7 {
                    self.sync_latched = false;
                }
                if state == 2 {
                    nav_emit(
                        host,
                        NavigationCommand::StandPoint {
                            leader: self.leader,
                            slot: self.slot,
                            point: None,
                        },
                    )?;
                }
            }
            5 if self.formation_id == 1 => {
                self.stop(host)?;
                self.animation_rate = 1.0;
            }
            5 if self.formation_id == 10 => {
                self.stop(host)?;
                self.animation_rate = 1.0;
                if let Some(effect) = self.effect.take() {
                    nav_emit(host, NavigationCommand::EffectDelete { effect })?;
                }
            }
            6 if self.formation_id == 8 => self.delete_torpedo(host, true)?,
            _ => {}
        }
        Ok(())
    }

    fn start_lines(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        let manager = host.manager(self.leader)?;
        let count = manager.members.iter().flatten().count();
        let other = if matches!(self.formation_id, 1 | 3 | 6) {
            if self.formation_id == 3 && self.slot == 2 {
                Some(self.leader)
            } else {
                (0..usize::from(self.slot))
                    .rev()
                    .find_map(|slot| manager.members[slot])
            }
        } else if count == 4 {
            if self.slot == 3 {
                Some(self.leader)
            } else {
                manager.members[3]
            }
        } else {
            Some(self.leader)
        };
        self.lines[0] = effect_reply(
            host,
            NavigationCommand::EffectCreate {
                kind: NavigatorEffectKind::RunLine,
                actor: self.actor,
                other,
            },
        )?;
        if matches!(self.formation_id, 2 | 5 | 9) {
            let second = if (count == 4 && self.slot == 3) || (count < 4 && self.slot == 1) {
                manager.members[2]
            } else {
                None
            };
            if let Some(other) = second {
                self.lines[1] = effect_reply(
                    host,
                    NavigationCommand::EffectCreate {
                        kind: NavigatorEffectKind::RunLine,
                        actor: self.actor,
                        other: Some(other),
                    },
                )?;
            }
        }
        Ok(())
    }

    fn target_sync(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        let target = if self.formation_id == 4 {
            let own = host.navigator_actor(self.actor)?;
            let direction = self.regulation(host)?.1;
            let enemies = host.normal_enemies(self.actor)?;
            if enemies.len() > ACTOR_SLOTS {
                return Err(invalid("navigator enemy sieve exceeds actor slots"));
            }
            let mut closest = f32::MAX;
            let mut selected = None;
            for candidate in enemies {
                // Guard::TargetSync 3C9208..3C931C: atan2f of the `sub.s`
                // deltas, the fmodf-folded difference, `abs.s`, and
                // `c.lt.s` pi/4 < d drops the candidate.
                let yaw = crate::world::fall_ground::atan2f(
                    ee::sub(candidate.position[0], own.position[0]),
                    ee::sub(candidate.position[2], own.position[2]),
                );
                if ee::lt(
                    f32::from_bits(0x3f49_0fdb),
                    crate::combat::control::folded_difference(yaw, direction),
                ) {
                    continue;
                }
                let distance =
                    horizontal_distance(own.position, candidate.position) - candidate.radius;
                if distance < closest {
                    closest = distance;
                    selected = Some(candidate.actor);
                }
            }
            selected
        } else if self.formation_id == 1 && !matches!(self.state, 3 | 4) {
            let manager = host.manager(self.leader)?;
            let previous = (0..usize::from(self.slot))
                .rev()
                .find_map(|slot| manager.members[slot]);
            let Some(previous) = previous else {
                return Ok(());
            };
            let target = host.navigator_actor(previous)?.target;
            if target.is_none() {
                return Ok(());
            }
            target
        } else {
            host.navigator_actor(self.leader)?.target
        };
        self.target = target;
        nav_emit(
            host,
            NavigationCommand::Target {
                actor: self.actor,
                target,
            },
        )
    }

    fn process(&mut self, host: &mut impl FormationNavigationHost, sync: f32) -> io::Result<()> {
        if host.navigator_actor(self.actor)?.status == 0 {
            return Ok(());
        }
        self.target_sync(host)?;
        if !self.changed {
            let leader = host.navigator_actor(self.leader)?.status;
            let flags = self.sync_flags();
            match leader {
                5 if flags & 1 != 0 => {
                    self.request_state(3, host)?;
                }
                6 if flags & 2 != 0 && !self.backstep_latched => {
                    self.request_state(4, host)?;
                }
                13 if flags & 4 != 0 => {
                    self.request_state(5, host)?;
                }
                _ => {}
            }
            if leader != 6 {
                self.backstep_latched = false;
            }
        }
        self.process_state(host, sync)?;
        self.check_state_change(host)?;
        let hold = host.navigator_actor(self.leader)?.held;
        if self.held != hold {
            let (point, direction) = self.regulation(host)?;
            let leader = host.navigator_actor(self.leader)?;
            self.held_offset = std::array::from_fn(|axis| point[axis] - leader.position[axis]);
            self.held_direction = direction;
            self.held = hold;
        }
        let own = host.navigator_actor(self.actor)?;
        if own.status == 2 {
            let cadence = if self.animation_rate >= 1.3 {
                (f32::from_bits(0x3e4c_ccce) * ((self.animation_rate - 1.3) / 1.7)) + 0.1
            } else {
                0.0
            };
            self.sweat_carry -= cadence * sync;
            if self.sweat_carry <= 0.0 {
                self.sweat_carry += 1.0;
                nav_emit(host, NavigationCommand::SweatPulse { actor: self.actor })?;
            }
        }
        if own.status == 2 && self.animation_rate >= 1.3 {
            if self.sweat.is_none() {
                self.sweat = effect_reply(
                    host,
                    NavigationCommand::EffectCreate {
                        kind: NavigatorEffectKind::Sweat,
                        actor: self.actor,
                        other: None,
                    },
                )?;
            }
        } else if let Some(effect) = self.sweat.take() {
            nav_emit(host, NavigationCommand::EffectDelete { effect })?;
        }
        self.process_specialized(host, sync)
    }

    fn sync_flags(&self) -> u8 {
        let flags = match self.state {
            0 => 7,
            1 | 7 => 4,
            2 => {
                if self.circle_moving {
                    4
                } else {
                    7
                }
            }
            3 => 6,
            _ => 0,
        };
        if self.formation_id == 1 {
            flags & !4
        } else {
            flags
        }
    }

    fn process_state(
        &mut self,
        host: &mut impl FormationNavigationHost,
        sync: f32,
    ) -> io::Result<()> {
        match self.state {
            0 => {
                self.face(None, host)?;
                if host.navigator_actor(self.actor)?.status == 1
                    && horizontal_distance(
                        host.navigator_actor(self.actor)?.position,
                        self.regulation(host)?.0,
                    ) > 3.0
                {
                    self.request_state(1, host)?;
                }
            }
            1 if self.formation_id == 7 => self.process_arrow_move(host, sync)?,
            1 | 7 => {
                self.process_move(host, sync)?;
                if self.state == 7 && self.formation_id == 10 {
                    self.animation_rate = 2.5;
                }
            }
            2 => self.process_cannot_move(host, sync)?,
            3 => {
                nav_emit(host, NavigationCommand::Guard { actor: self.actor })?;
                if host.navigator_actor(self.leader)?.status != 5 {
                    self.request_state(0, host)?;
                }
                let target = if matches!(self.formation_id, 4 | 6 | 9) {
                    None
                } else {
                    host.navigator_actor(self.actor)?.target
                };
                self.face(target, host)?;
            }
            4 => {
                if host.navigator_actor(self.actor)?.status != 6 {
                    self.request_state(0, host)?;
                }
            }
            5 if self.formation_id == 1 => self.process_wave_move(host)?,
            5 if self.formation_id == 8 => self.process_rotate_sync(host, sync)?,
            5 if self.formation_id == 10 => self.process_side(host)?,
            6 if self.formation_id == 8 => self.process_torpedo(host)?,
            5 if self.formation_id == 6 => {
                if self.wide_wait != 0 {
                    self.wide_wait -= 1;
                } else if !host.manager(self.leader)?.ready[usize::from(self.slot)] {
                    self.request_state(0, host)?;
                }
            }
            5 | 6 => {
                let status = host.navigator_actor(self.actor)?.status;
                if !matches!(status, 3 | 4 | 13 | 14 | 15) {
                    self.request_state(if self.formation_id == 10 { 7 } else { 0 }, host)?;
                }
                if self.formation_id == 2
                    && matches!(status, 3 | 4)
                    && !host.manager(self.leader)?.surround_besiege
                {
                    self.request_state(0, host)?;
                    action_emit(
                        host,
                        FormationActionCommand::Forward {
                            actor: self.actor,
                            direction: -1,
                            speed: self.animation_rate,
                            reverse: true,
                        },
                    )?;
                }
            }
            0xfe => {}
            _ => {
                return Err(invalid(
                    "formation navigator current state is not allocated",
                ));
            }
        }
        Ok(())
    }

    fn process_move(
        &mut self,
        host: &mut impl FormationNavigationHost,
        sync: f32,
    ) -> io::Result<()> {
        let point = self.regulation(host)?.0;
        if self.arrived(point, 0.0, host)? {
            action_emit(
                host,
                FormationActionCommand::SetPosition {
                    actor: self.actor,
                    position: point,
                },
            )?;
            self.request_state(0, host)?;
            return Ok(());
        }
        if self.cannot_move(point, true, host)? {
            self.request_state(2, host)?;
            return Ok(());
        }
        self.move_point(point, host)?;
        self.adjust_animation_speed(point, host, sync)
    }

    fn process_cannot_move(
        &mut self,
        host: &mut impl FormationNavigationHost,
        sync: f32,
    ) -> io::Result<()> {
        let point = self.regulation(host)?.0;
        if !self.cannot_move(point, false, host)? {
            self.request_state(1, host)?;
        }
        let own = host.navigator_actor(self.actor)?;
        let leader = host.navigator_actor(self.leader)?;
        // CannotMove::Process 3CB0A0..3CB11C: `sqrt.s` horizontal lengths,
        // `c.le.s` against the range and against `mul.s` 0.8 * range.
        let distance = horizontal_distance(leader.position, own.position);
        let inner = ee::mul(f32::from_bits(0x3f4c_cccd), self.circle_range);
        if !self.circle_moving && ee::le(self.circle_range, distance) {
            self.move_point(leader.position, host)?;
            self.circle_moving = true;
        } else if self.circle_moving && ee::le(distance, inner) {
            self.stop(host)?;
            self.circle_moving = false;
        }
        if self.circle_moving {
            // 3CB170..3CB1E0: atan2f(own - leader), fast_sincosf, the
            // (0, 0, 0.8 * range) offset turned by `mula.s`/`madd.s`, plus
            // the leader position (`add.s`).
            let yaw = crate::world::fall_ground::atan2f(
                ee::sub(own.position[0], leader.position[0]),
                ee::sub(own.position[2], leader.position[2]),
            );
            let [cos, sin] = crate::particles::math::fast_sincos(yaw);
            self.adjust_animation_speed(
                [
                    ee::add(
                        ee::add(ee::mul(0.0, cos), ee::mul(inner, sin)),
                        leader.position[0],
                    ),
                    ee::add(0.0, leader.position[1]),
                    ee::add(
                        ee::add(ee::mul(0.0, ee::neg(sin)), ee::mul(inner, cos)),
                        leader.position[2],
                    ),
                ],
                host,
                sync,
            )?;
        } else {
            self.animation_rate = 1.0;
        }
        nav_emit(
            host,
            NavigationCommand::StandPoint {
                leader: self.leader,
                slot: self.slot,
                point: if self.obstacle == 1 {
                    Some(point)
                } else {
                    None
                },
            },
        )
    }

    fn process_wave_move(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        let own = host.navigator_actor(self.actor)?;
        let Some(target) = own.target else {
            self.request_state(0, host)?;
            return Ok(());
        };
        if !matches!(own.status, 1 | 2) {
            self.request_state(0, host)?;
        }
        let other = host.navigator_actor(target)?;
        if horizontal_distance(own.position, other.position) < 50.0 + own.radius + other.radius {
            self.request_state(6, host)?;
            return Ok(());
        }
        nav_emit(
            host,
            NavigationCommand::MoveCharacter {
                actor: self.actor,
                target,
                mode: self.move_mode,
                magnitude: self.animation_rate,
                flags: self.move_flags,
            },
        )
    }

    fn process_arrow_move(
        &mut self,
        host: &mut impl FormationNavigationHost,
        sync: f32,
    ) -> io::Result<()> {
        if host.manager(self.leader)?.rush_active {
            self.sync_latched = true;
            let (point, direction) = self.regulation(host)?;
            if self.arrived(point, 0.0, host)? {
                action_emit(
                    host,
                    FormationActionCommand::SetPosition {
                        actor: self.actor,
                        position: point,
                    },
                )?;
                self.animation_rate = self.animation_rate.max(1.5);
                action_emit(
                    host,
                    FormationActionCommand::MoveToDirection {
                        actor: self.actor,
                        direction: self.move_mode,
                        speed: self.animation_rate,
                        yaw: direction,
                        flags: self.move_flags,
                    },
                )?;
            } else {
                self.move_point(point, host)?;
                self.adjust_animation_speed(point, host, sync)?;
            }
        } else if self.sync_latched {
            action_emit(
                host,
                FormationActionCommand::Bend {
                    actor: self.actor,
                    kind: 0,
                    first: 5.0,
                    second: 10.0,
                    third: 15.0,
                },
            )?;
            self.request_state(0, host)?;
        } else {
            self.process_move(host, sync)?;
        }
        Ok(())
    }

    fn enter_side(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        let own = host.navigator_actor(self.actor)?;
        let Some(target) = own.target else {
            return Ok(());
        };
        let target = host.navigator_actor(target)?;
        let leader = host.navigator_actor(self.leader)?;
        self.side_offset = attack_side_offset(
            leader.position,
            target.position,
            own.radius,
            target.radius,
            self.slot,
        );
        self.animation_rate = invalidate_speed(3.0, own.speed_bonus);
        if let Some(effect) = self.effect.take() {
            nav_emit(host, NavigationCommand::EffectDelete { effect })?;
        }
        self.effect = effect_reply(
            host,
            NavigationCommand::EffectCreate {
                kind: NavigatorEffectKind::AttackRun,
                actor: self.actor,
                other: None,
            },
        )?;
        Ok(())
    }

    fn process_side(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        let Some(target) = host.navigator_actor(self.actor)?.target else {
            self.request_state(0, host)?;
            return Ok(());
        };
        let target = host.navigator_actor(target)?;
        let point = std::array::from_fn(|axis| target.position[axis] + self.side_offset[axis]);
        if self.cannot_move(point, true, host)? {
            self.request_state(6, host)?;
        }
        if self.arrived(point, 20.0, host)? {
            self.request_state(6, host)?;
        }
        self.move_point(point, host)
    }

    fn process_rotate_sync(
        &mut self,
        host: &mut impl FormationNavigationHost,
        sync: f32,
    ) -> io::Result<()> {
        let (point, direction) = self.regulation(host)?;
        if self.rotate_phase == 0 {
            if self.arrived(point, 0.0, host)? {
                action_emit(
                    host,
                    FormationActionCommand::SetPosition {
                        actor: self.actor,
                        position: point,
                    },
                )?;
                self.rotate_phase = 1;
            } else if self.cannot_move(point, true, host)? {
                self.rotate_phase = 1;
            } else {
                self.move_point(point, host)?;
                self.adjust_animation_speed(point, host, sync)?;
            }
        } else if self.rotate_phase == 1 {
            action_emit(
                host,
                FormationActionCommand::RotateTo {
                    actor: self.actor,
                    yaw: direction,
                    force: false,
                },
            )?;
            // Kamikaze RotateSync 3C7990..3C7A94: the fmodf-folded yaw
            // difference, `abs.s`, `c.lt.s` 5 degrees.
            if ee::lt(
                crate::combat::control::folded_difference(
                    direction,
                    host.navigator_actor(self.actor)?.yaw,
                ),
                f32::from_bits(0x3db2_b8c2),
            ) {
                self.request_state(6, host)?;
            }
        }
        Ok(())
    }

    fn process_torpedo(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        let own = host.navigator_actor(self.actor)?;
        if !matches!(own.status, 9..=11) {
            self.request_state(0, host)?;
        }
        if own.status != 9 || !(2..4).contains(&own.fall_state) {
            self.delete_torpedo(host, true)?;
        }
        Ok(())
    }

    fn make_explosion(
        &mut self,
        host: &mut impl FormationNavigationHost,
        point: Option<[f32; 3]>,
    ) -> io::Result<()> {
        if let Some(index) = self.explosions.iter().position(Option::is_none) {
            self.explosions[index] = actor_reply(
                host,
                NavigationCommand::ExplosionCreate {
                    actor: self.actor,
                    point,
                },
            )?;
            self.exploded = true;
        }
        Ok(())
    }
    fn delete_torpedo(
        &mut self,
        host: &mut impl FormationNavigationHost,
        explode: bool,
    ) -> io::Result<()> {
        if let Some(effect) = self.torpedo.take() {
            nav_emit(host, NavigationCommand::TorpedoDelete { effect })?;
            self.contacts = 0;
            if explode {
                if !self.exploded {
                    self.make_explosion(host, None)?;
                }
                self.exploded = false;
            }
        }
        Ok(())
    }

    fn process_specialized(
        &mut self,
        host: &mut impl FormationNavigationHost,
        _sync: f32,
    ) -> io::Result<()> {
        match self.formation_id {
            1 => {
                let manager = host.manager(self.leader)?;
                if let Some(previous) = (0..usize::from(self.slot))
                    .rev()
                    .find_map(|slot| manager.members[slot])
                {
                    let status = host.navigator_actor(previous)?.status;
                    if !self.sync_latched && matches!(status, 13 | 15) {
                        self.request_state(5, host)?;
                        self.sync_latched = true;
                    } else if self.sync_latched
                        && !matches!(self.state, 5 | 6)
                        && !matches!(status, 13 | 2)
                    {
                        self.sync_latched = false;
                    }
                }
            }
            2 => {
                if self.sync_latched && host.navigator_actor(self.leader)?.status != 13 {
                    self.sync_latched = false;
                }
            }
            7 => {
                if host.manager(self.leader)?.rush_active {
                    self.request_state(1, host)?;
                }
            }
            9 => {
                let ready = match self.state {
                    0 => true,
                    1 | 2 | 5 => self.arrived(self.regulation(host)?.0, 100.0, host)?,
                    _ => false,
                };
                nav_emit(
                    host,
                    NavigationCommand::Ready {
                        leader: self.leader,
                        slot: self.slot,
                        value: ready,
                    },
                )?;
            }
            8 => {
                if let Some(effect) = self.torpedo {
                    let facts = host.explosion(effect)?;
                    if facts.contacts > self.contacts {
                        self.contacts = facts.contacts;
                        self.make_explosion(host, Some(facts.point))?;
                    }
                }
                for effect in self.explosions.into_iter().flatten() {
                    let facts = host.explosion(effect)?;
                    if facts.damage >= 0 {
                        nav_emit(host, NavigationCommand::ClearExplosionDamage { effect })?;
                        let amount = (f32::from_bits(0x3ecc_cccd) * facts.damage as f32
                            + f32::from_bits(0x3f7d_70a4))
                        .trunc() as i32;
                        nav_emit(
                            host,
                            NavigationCommand::SpoilHp {
                                actor: self.actor,
                                amount,
                            },
                        )?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn delete(&mut self, host: &mut impl FormationNavigationHost) -> io::Result<()> {
        if self.stage == FormationControlStage::Summoning {
            self.summon.delete(self.actor, host, false)?;
            nav_emit(
                host,
                NavigationCommand::SummonFinished {
                    leader: self.leader,
                },
            )?;
        }
        if self.state != 0xfe {
            self.exit_state(self.state, host)?;
            self.state = 0xfe;
            self.pending = 0xff;
        }
        for effect in [self.sweat.take(), self.effect.take()]
            .into_iter()
            .chain(self.lines.iter_mut().map(Option::take))
            .flatten()
        {
            nav_emit(host, NavigationCommand::EffectDelete { effect })?;
        }
        self.delete_torpedo(host, false)?;
        if let Some(distance) = self.saved_suitable_distance.take()
            && distance >= 0.0
        {
            nav_emit(
                host,
                NavigationCommand::SuitableDistance {
                    actor: self.actor,
                    distance,
                },
            )?;
        }
        Ok(())
    }

    pub fn character_deleted(&mut self, actor: ActorId) {
        if self.target == Some(actor) {
            self.target = None;
        }
        if self.torpedo == Some(actor) {
            self.torpedo = None;
            // Kamikaze CharacterDeleted3CCE3C..40 resets both +80 and +A4.
            self.contacts = 0;
        }
        for effect in &mut self.explosions {
            if *effect == Some(actor) {
                *effect = None;
            }
        }
    }

    pub fn combo_branch_allowed(&self, host: &impl FormationNavigationHost) -> io::Result<bool> {
        if self.formation_id != 10 || self.state != 6 {
            return Ok(false);
        }
        let own = host.navigator_actor(self.actor)?;
        let leader = host.navigator_actor(self.leader)?;
        let step = leader.chain.wrapping_add(u8::from(leader.combo_accept));
        Ok(own.chain < step)
    }

    pub fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        for actor in [
            Some(self.actor),
            Some(self.leader),
            self.target,
            self.torpedo,
        ]
        .into_iter()
        .chain(self.explosions)
        {
            fold(u32::from(actor.is_some()));
            if let Some(actor) = actor {
                fold(u32::from(actor.index));
                fold(actor.generation);
            }
        }
        for value in [
            self.slot,
            self.formation_id,
            self.stage as u8,
            self.state,
            self.pending,
            self.pause_mask,
            self.obstacle,
        ] {
            fold(u32::from(value));
        }
        fold(self.move_mode as u32);
        fold(self.move_flags);
        for value in [
            self.animation_rate,
            self.dist_per_time,
            self.held_direction,
            self.circle_range,
            self.sweat_carry,
            self.summon.delay,
            self.summon.remaining,
        ] {
            fold(value.to_bits());
        }
        fold(u32::from(self.saved_suitable_distance.is_some()));
        if let Some(value) = self.saved_suitable_distance {
            fold(value.to_bits());
        }
        for value in [
            self.backstep_latched,
            self.removed,
            self.held,
            self.changed,
            self.circle_moving,
            self.sync_latched,
            self.exploded,
        ] {
            fold(u32::from(value));
        }
        for value in self
            .held_offset
            .into_iter()
            .chain(self.summon.target)
            .chain(self.summon.posture)
            .chain(self.side_offset)
        {
            fold(value.to_bits());
        }
        fold(u32::from(self.wide_wait));
        fold(u32::from(self.rotate_phase));
        fold(self.contacts);
        for value in [self.sweat, self.effect].into_iter().chain(self.lines) {
            fold(u32::from(value.is_some()));
            if let Some(value) = value {
                fold(value);
            }
        }
        fold(self.summon.stage as u32);
        fold(u32::from(self.summon.effect.is_some()));
        if let Some(value) = self.summon.effect {
            fold(value);
        }
        fold(u32::from(self.summon.controller.is_some()));
        if let Some(value) = self.summon.controller {
            fold(value);
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
/// VU0 (x*x + y*y) + z*z, VSQRT (IsArrived 3CB9C4, AdjustAnimationSpeed
/// 3CB8C8).
fn length(value: [f32; 3]) -> f32 {
    crate::vu0::length(value)
}
/// MoveToSide::Enter 3C6A8C..3C6B30: atan2f(leader - target) (sp+60 is the
/// manager's member 0, sp+70 the target), the sc_fOffset 3F3878 row for the
/// slot turned by `mula.s`/`madd.s`, times `add.s` 20 + (own + target radius).
fn attack_side_offset(
    leader: [f32; 3],
    target: [f32; 3],
    own_radius: f32,
    target_radius: f32,
    slot: u8,
) -> [f32; 3] {
    let yaw = crate::world::fall_ground::atan2f(
        ee::sub(leader[0], target[0]),
        ee::sub(leader[2], target[2]),
    );
    let (x, z) = match slot {
        0 => (0.0, 0.0),
        1 => (1.0, 0.0),
        2 => (-1.0, 0.0),
        _ => (0.0, -1.0),
    };
    let [cos, sin] = crate::particles::math::fast_sincos(yaw);
    let radius = ee::add(20.0, ee::add(own_radius, target_radius));
    [
        ee::mul(ee::add(ee::mul(x, cos), ee::mul(z, sin)), radius),
        0.0,
        ee::mul(ee::add(ee::mul(x, ee::neg(sin)), ee::mul(z, cos)), radius),
    ]
}

/// The navigators' XZ length (CannotMove 3CB0A0..3CB0B0, GetDistanceTo
/// 3D3DCC..3D3DE0): `sub.s`, `mul.s`, `add.s` x*x + z*z, `sqrt.s`.
fn horizontal_distance(from: [f32; 3], to: [f32; 3]) -> f32 {
    let dx = ee::sub(to[0], from[0]);
    let dz = ee::sub(to[2], from[2]);
    ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz)))
}
fn invalidate_speed(value: f32, bonus: i16) -> f32 {
    if bonus != 0 {
        value / ((100.0 + f32::from(bonus.min(50))) / 100.0)
    } else {
        value
    }
}
fn action_emit(
    host: &mut impl FormationNavigationHost,
    command: FormationActionCommand,
) -> io::Result<()> {
    host.execute(command)?;
    Ok(())
}
fn nav_emit(host: &mut impl FormationNavigationHost, command: NavigationCommand) -> io::Result<()> {
    host.execute_navigation(command)?;
    Ok(())
}
fn effect_reply(
    host: &mut impl FormationNavigationHost,
    command: NavigationCommand,
) -> io::Result<Option<u32>> {
    match host.execute_navigation(command)? {
        NavigationReply::Effect(value) => Ok(value),
        _ => Err(invalid("navigator effect has no allocation result")),
    }
}
fn actor_reply(
    host: &mut impl FormationNavigationHost,
    command: NavigationCommand,
) -> io::Result<Option<ActorId>> {
    match host.execute_navigation(command)? {
        NavigationReply::Actor(value) => Ok(value),
        _ => Err(invalid("navigator clone has no allocation result")),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/formation_navigation.rs"]
mod tests;
