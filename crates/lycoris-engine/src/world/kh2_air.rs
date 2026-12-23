//! Mod feature `kh2-combo` in the air: the jump's arc, air-combo hops,
//! Aerial Dodge and Glide. The arc owns Jack's height; each frame's move goes
//! through the battle collision like root motion, so walls still stop him.
use super::super::{EventAssets, World};
use crate::{
    actors::ActorId,
    combat::kh2_abilities::Ability,
    combat::kh2_casters::quick_run_caster,
    combat::kh2_combo::{
        DODGE, Data, FALL, Flight, GLIDE, HOVER, JUMP, LAND, Motion, Move, RECOVER, RUN, RUN_END,
        Run, State,
    },
    placement::Posture,
    rng::EngineRandom,
};
use std::io;

/// Stick length from which the jump takes off and steers at run speed.
const RUN_STICK: f32 = 0.8;
/// Stick length below which the stick counts as released.
const DEAD_STICK: f32 = 0.1;
/// Rise ticks before the top of the arc at which the fall motion starts.
const FALL_LEAD: f32 = 5.0;
/// A rise can be cut short only between these ticks (and the fall lead).
const CUT_FROM: f32 = 6.0;

fn length(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn unit(v: [f32; 2]) -> Option<[f32; 2]> {
    let l = length(v);
    (l > 1e-6).then(|| [v[0] / l, v[1] / l])
}

/// `from` turned toward `to` by at most `rate` radians.
pub(super) fn turn_toward(from: f32, to: f32, rate: f32) -> f32 {
    let mut delta = (to - from) % std::f32::consts::TAU;
    if delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    } else if delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    from + delta.clamp(-rate, rate)
}

impl World {
    /// Whether Jack is in a KH2 jump (taking off counts).
    pub(super) fn kh2_in_air(&self, id: ActorId) -> bool {
        self.kh2_state(id).flight.is_some()
    }

    /// This frame's stick and held buttons, for the arc and the glide.
    pub(super) fn kh2_air_input(&mut self, id: ActorId, stick: [f32; 2], jump: bool, glide: bool) {
        if let Some(flight) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_combo.as_mut())
            .and_then(|state| state.flight.as_mut())
        {
            flight.stick = stick;
            flight.jump_held = jump;
            flight.glide_held = glide;
        }
    }

    /// Starts air move `motion` on Jack as a one-shot move.
    fn kh2_air_motion(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        chosen: Move,
        random: &mut EngineRandom,
    ) -> bool {
        self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            character
                .action
                .kh2_start_move(chosen.motion, true, parameters, catalog)
        })
        .is_ok()
    }

    /// Faces Jack along `yaw` now. The rotate controller owns the posture
    /// each frame, so it takes the new facing as both current and target.
    pub(super) fn kh2_face(&mut self, id: ActorId, yaw: f32) -> io::Result<()> {
        if let Some(actor) = self.actors.get_mut(id) {
            let posture = Posture::from_yaw(yaw);
            actor.rotate.set_chara_posture_smooth(posture);
            actor.rotate.set_chara_posture(posture);
            actor.placement.posture = posture;
        }
        Ok(())
    }

    fn kh2_yaw(&self, id: ActorId) -> f32 {
        self.actors
            .get(id)
            .map_or(0.0, |actor| actor.local_posture().yaw)
    }

    /// The back button: a jump on the ground, Aerial Dodge in the air.
    pub(super) fn kh2_jump_press(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        stick: [f32; 2],
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(());
        };
        let Some(air) = self.kh2_air() else {
            return Ok(());
        };
        let Some(kind) = self.battle.character(id).map(|c| c.action.kind) else {
            return Ok(());
        };
        if kind == 4 {
            return Ok(());
        }
        let mut state = self.kh2_state(id);
        let direction = (length(stick) > DEAD_STICK).then(|| unit(stick)).flatten();
        if state.run.is_some() && state.flight.is_some() {
            // A floating run takes no jump.
            return Ok(());
        }
        if let Some(flight) = state.flight.as_ref() {
            let past_cancel = air.air_move(flight.motion).is_none_or(|current| {
                self.kh2_air_move_time(id, flight, current) >= current.cancel
            });
            let equipped = self.kh2_abilities().value(Ability::AerialDodge) > 0;
            if !equipped || !flight.dodge_ready || flight.t <= 0.0 || !past_cancel {
                return Ok(());
            }
            if !self.kh2_air_motion(assets, id, air.dodge, random) {
                return Ok(());
            }
            let flight = state.flight.as_mut().expect("checked above");
            flight.launch(flight.y, air.dodge_height, air.gravity);
            flight.velocity = direction.map_or([0.0; 2], |d| {
                [d[0] * air.dodge_speed, d[1] * air.dodge_speed]
            });
            flight.dodge_ready = false;
            flight.motion = DODGE;
            flight.motion_tick = 0;
            self.kh2_set_state(id, state);
            if let Some(d) = direction {
                self.kh2_face(id, d[0].atan2(d[1]))?;
            }
            return Ok(());
        }
        // A roll, guard, block or landing lets a jump in from its cancel tick.
        let cancel = match data.move_for(state.defend) {
            Some(current) if state.defend_tick < current.cancel => return Ok(()),
            Some(_) => true,
            None => false,
        };
        let started = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            character
                .action
                .kh2_start_move(air.jump.motion, cancel, parameters, catalog)
        });
        if started.is_err() {
            return Ok(());
        }
        let y = self
            .actors
            .get(id)
            .map_or(0.0, |actor| actor.local_position().y);
        let mut flight = Flight {
            ground: y,
            dodge_ready: true,
            motion: JUMP,
            jump_held: true,
            stick,
            ..Flight::default()
        };
        flight.launch(y, air.height, air.gravity);
        flight.t = -f32::from(air.takeoff);
        let speed = if length(stick) >= RUN_STICK {
            air.run
        } else {
            air.walk
        };
        flight.velocity = direction.map_or([0.0; 2], |d| [d[0] * speed, d[1] * speed]);
        state = State {
            flight: Some(flight),
            ..State::default()
        };
        self.kh2_set_state(id, state);
        Ok(())
    }

    /// Aerial Recovery: the back button while a blow carries Jack through the
    /// air, once it has carried him a while, jumps out of it toward the
    /// stick. Returns whether it started.
    pub(super) fn kh2_aerial_recovery(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        stick: [f32; 2],
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(air) = self.kh2_air() else {
            return Ok(false);
        };
        let Some(recover) = air.recover else {
            return Ok(false);
        };
        if self.kh2_abilities().value(Ability::AerialRecovery) == 0 {
            return Ok(false);
        }
        let after = crate::world::kh2_combo::BLOWN_TIME - f32::from(recover.after);
        let blown = self.battle.character(id).is_some_and(|character| {
            character.action.kind == 16 && character.action.damage_chain_time <= after
        }) && self
            .actors
            .get(id)
            .and_then(|actor| actor.fall.as_ref())
            .is_some_and(|fall| (2..=6).contains(&fall.section));
        if !blown {
            return Ok(false);
        }
        self.kh2_air_takeoff(assets, id)?;
        if !self.kh2_air_motion(assets, id, recover.motion, random) {
            return Ok(false);
        }
        if let Some(character) = self.battle.character_mut(id) {
            character.action.post_get_up_window = f32::from(recover.invincible);
        }
        let direction = (length(stick) > DEAD_STICK).then(|| unit(stick)).flatten();
        let mut state = self.kh2_state(id);
        if let Some(flight) = state.flight.as_mut() {
            flight.launch(flight.y, recover.height, air.gravity);
            flight.velocity =
                direction.map_or([0.0; 2], |d| [d[0] * recover.speed, d[1] * recover.speed]);
            // The blow's jump does not give Aerial Dodge back.
            flight.dodge_ready = false;
            flight.motion = RECOVER;
            flight.motion_tick = 0;
            flight.stick = stick;
        }
        self.kh2_set_state(id, state);
        if let Some(d) = direction {
            self.kh2_face(id, d[0].atan2(d[1]))?;
        }
        // A212 starts body caster 0 on frame zero. The motion's sound cue
        // already plays its audio, so only start the visual here.
        let _ = self.kh2_start_body_caster(id, 0);
        Ok(true)
    }

    /// Quick Run along `direction` (x, z, unit length) at Jack's level.
    /// Returns whether it started.
    pub(super) fn kh2_quick_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        direction: [f32; 2],
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let Some(data) = self.kh2_combo.clone() else {
            return Ok(false);
        };
        let (Some(moves), Some(level)) = (
            data.air.and_then(|air| air.quick_run),
            data.quick_run_for(&self.kh2_abilities()),
        ) else {
            return Ok(false);
        };
        if self.kh2_in_air(id) {
            return Ok(false);
        }
        let started = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            let parameters = character.action_parameters();
            let effects =
                character
                    .action
                    .kh2_start_move(moves.run.motion, true, parameters, catalog)?;
            if level.invincible > 0 {
                character.action.post_get_up_window = f32::from(level.invincible);
            }
            Ok(effects)
        });
        if started.is_err() {
            return Ok(false);
        }
        self.battle_kh2_air_ground(assets, id, true)?;
        self.kh2_face(id, direction[0].atan2(direction[1]))?;
        // The run floats: a carried flight keeps Jack's height over drops.
        let y = self
            .actors
            .get(id)
            .map_or(0.0, |actor| actor.local_position().y);
        self.kh2_set_state(
            id,
            State {
                defend: RUN,
                run: Some(Run::start(direction, level)),
                flight: Some(Flight::carried(y)),
                // Square started it, so it is held.
                square_held: true,
                ..State::default()
            },
        );
        // From the second level the run starts an effect round Jack.
        if let Some(caster) = quick_run_caster(self.kh2_abilities().value(Ability::QuickRun))
            && let Some(clip) = self.kh2_start_body_caster(id, caster)
            && let Some(at) = self.kh2_voice_place(id)
        {
            self.kh2_magic_sound(id, clip, at);
        }
        Ok(true)
    }

    /// One tick of Quick Run: the hold runs down while Square stays held;
    /// when it ends the slow-down plays, and its float ends in a fall.
    pub(super) fn kh2_quick_run_tick(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        data: &Data,
        random: &mut EngineRandom,
        mut state: State,
    ) -> io::Result<State> {
        let Some(mut run) = state.run else {
            return Ok(state);
        };
        let ended = run.tick(state.square_held);
        state.run = Some(run);
        let moves = data.air.and_then(|air| air.quick_run);
        let float_end = moves.map_or(0, |moves| moves.float_end);
        if let Some(mut flight) = state
            .flight
            .clone()
            .filter(|_| !state.run_floating(float_end))
        {
            // Gravity takes Jack again: the run ends in a fall from where he
            // is with its last move, which lands at once on a floor.
            if let Some(air) = self.kh2_air() {
                flight.release(air.gravity, air.ledge_speed);
                state = State {
                    flight: Some(flight.clone()),
                    sound: state.sound,
                    ..State::default()
                };
                self.kh2_set_state(id, state.clone());
                if self.kh2_air_motion(assets, id, air.fall, random) {
                    flight.motion = FALL;
                    flight.motion_tick = 0;
                }
                flight.dropped = false;
                state.flight = Some(flight);
                self.kh2_set_state(id, state.clone());
                return Ok(state);
            }
        }
        if ended
            && state.defend == RUN
            && let Some(moves) = moves
        {
            self.kh2_set_state(id, state.clone());
            if self.kh2_air_motion(assets, id, moves.end, random) {
                state.defend = RUN_END;
                state.defend_tick = 0;
            }
        }
        self.kh2_set_state(id, state.clone());
        Ok(state)
    }

    /// Square in the air: Glide with the stick held, else a hover, once Jack
    /// is high enough.
    pub(super) fn kh2_glide_press(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(air) = self.kh2_air() else {
            return Ok(());
        };
        let mut state = self.kh2_state(id);
        let Some(flight) = state.flight.as_ref().filter(|_| state.run.is_none()) else {
            return Ok(());
        };
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4);
        if attacking
            || self.kh2_abilities().value(Ability::Glide) == 0
            || flight.t <= 0.0
            || matches!(flight.motion, GLIDE | HOVER)
            || self.kh2_above_ground(id, flight.y) <= air.glide_min_height
        {
            return Ok(());
        }
        let (motion, chosen) = if length(flight.stick) > DEAD_STICK {
            (GLIDE, air.glide)
        } else {
            (HOVER, air.hover)
        };
        if !self.kh2_air_motion(assets, id, chosen, random) {
            return Ok(());
        }
        let flight = state.flight.as_mut().expect("checked above");
        flight.motion = motion;
        flight.motion_tick = 0;
        flight.glide_held = true;
        // The glide's frame starts with it.
        flight.frame = 0;
        self.kh2_set_state(id, state);
        Ok(())
    }

    /// The bodies that push `id` this frame while Jack is in the air: Jack
    /// and anyone whose top (feet plus walk height) is below his feet no
    /// longer push each other.
    pub(crate) fn kh2_air_bodies(
        &self,
        id: ActorId,
        bodies: &[crate::movement::battle_floor::BattleBody],
    ) -> Option<Vec<crate::movement::battle_floor::BattleBody>> {
        let jack = self
            .battle
            .characters
            .iter()
            .map(|c| c.actor)
            .find(|actor| {
                self.kh2_combo_owner(*actor)
                    && self
                        .kh2_state(*actor)
                        .flight
                        .is_some_and(|flight| flight.t > 0.0)
            })?;
        let jack_slot = usize::from(jack.index);
        let feet = self.actors.get(jack)?.local_position().y;
        let below = |body: &crate::movement::battle_floor::BattleBody| {
            let height = self
                .actors
                .iter()
                .find(|actor| usize::from(actor.id.index) == body.slot)
                .and_then(|actor| actor.camera_walk)
                .map(|walk| walk.height.abs())
                .filter(|height| *height > 0.0)
                .unwrap_or(2.0 * body.radius);
            body.position[1] - feet > height
        };
        if id == jack {
            return Some(bodies.iter().filter(|body| !below(body)).copied().collect());
        }
        let me = bodies
            .iter()
            .find(|body| body.slot == usize::from(id.index))?;
        below(me).then(|| {
            bodies
                .iter()
                .filter(|body| body.slot != jack_slot)
                .copied()
                .collect()
        })
    }

    /// A ground row that launches: Jack leaves the ground now, with the
    /// arc's other state fresh.
    pub(super) fn kh2_air_takeoff(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(y) = self.actors.get(id).map(|actor| actor.local_position().y) else {
            return Ok(());
        };
        let mut state = self.kh2_state(id);
        state.flight = Some(Flight {
            base: y,
            y,
            ground: y,
            t: 1.0,
            dodge_ready: true,
            ..Flight::default()
        });
        self.kh2_set_state(id, state);
        self.battle_kh2_air_ground(assets, id, true)
    }

    /// Height of `y` above the floor under Jack (y down), or 0 with none.
    fn kh2_above_ground(&self, id: ActorId, y: f32) -> f32 {
        self.actors
            .get(id)
            .map(|actor| actor.floor.last_height)
            .filter(|floor| *floor != crate::movement::FOLLOW_OFF_HEIGHT)
            .map_or(0.0, |floor| floor - y)
    }

    /// An air attack is a small new jump toward the target: high enough to
    /// reach it, fast enough to close the distance by the top of the hop.
    pub(super) fn kh2_air_attack_launch(&mut self, id: ActorId, motion: &Motion) {
        let (Some(launch), Some(air)) = (motion.air, self.kh2_air()) else {
            return;
        };
        let aimed = self.kh2_target(id);
        let Some(me) = self.battle.character(id) else {
            return;
        };
        let target = aimed
            .and_then(|target| self.battle.character(target))
            .map(|target| (target.actor, target.position));
        let me_position = me.position;
        let yaw = self.kh2_yaw(id);
        let (height, speed, direction) = match target {
            Some((target, position)) => {
                let to = [position[0] - me_position[0], position[2] - me_position[2]];
                let distance = length(to);
                let highest = launch.max + if launch.raise { air.height } else { 0.0 };
                // Measured between aim points: Jack's above his feet, the
                // enemy's at its middle, as the attack table sees it.
                let (rise, radius, middle) = match air.point {
                    Some((rise, radius)) => (rise, radius, self.kh2_middle(target)),
                    None => (
                        0.0,
                        self.battle_move_collision_radius(id).unwrap_or(0.0),
                        0.0,
                    ),
                };
                let height =
                    ((me_position[1] - rise) - (position[1] - middle)).clamp(launch.min, highest);
                let rise = (2.0 * height / air.gravity).sqrt().max(1.0);
                let radii = radius + self.battle_move_collision_radius(target).unwrap_or(0.0);
                let speed = ((distance - radii + launch.adjust) / rise)
                    .clamp(launch.speed.0, launch.speed.1);
                (height, speed, unit(to).unwrap_or([yaw.sin(), yaw.cos()]))
            }
            None => (launch.launch, launch.speed.1, [yaw.sin(), yaw.cos()]),
        };
        if let Some(flight) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.kh2_combo.as_mut())
            .and_then(|state| state.flight.as_mut())
        {
            flight.launch(flight.y, height, air.gravity);
            flight.velocity = [direction[0] * speed, direction[1] * speed];
            flight.motion = 0;
            flight.motion_tick = 0;
        }
    }

    /// Whether an attack press may start an air combo hit now: after the
    /// jump's or dodge's cancel tick, or while falling or gliding.
    pub(super) fn kh2_air_attack_ready(&self, id: ActorId) -> Option<bool> {
        let flight = self.kh2_state(id).flight?;
        if flight.t <= 0.0 {
            return Some(false);
        }
        let air = self.kh2_air()?;
        Some(
            air.air_move(flight.motion).is_none_or(|current| {
                self.kh2_air_move_time(id, &flight, current) >= current.cancel
            }),
        )
    }

    /// The time an air move's windows are read at: its clip's own time,
    /// held at the start through the blend-in, while the clip plays.
    fn kh2_air_move_time(&self, id: ActorId, flight: &Flight, current: Move) -> u16 {
        self.kh2_clip_time(id, current.motion)
            .unwrap_or(flight.motion_tick)
    }

    /// One frame of air motions: the fall starts near the top of the arc,
    /// looping moves restart, the glide follows the stick and ends on
    /// release, and a landing plays the landing motion.
    pub(super) fn kh2_air_tick(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        data: &Data,
        random: &mut EngineRandom,
        mut state: State,
    ) -> io::Result<State> {
        let Some(air) = self.kh2_air() else {
            return Ok(state);
        };
        let Some(mut flight) = state.flight.clone() else {
            return Ok(state);
        };
        let kind = self.battle.character(id).map_or(0, |c| c.action.kind);
        // The limit's motion has no gravity and never lands while it holds:
        // started from a jump or a fall, its own move carries Jack from
        // where he is, as it does from the ground.
        let limit_holds = state
            .motion
            .and_then(|index| data.motions.get(usize::from(index)))
            .is_some_and(|motion| {
                motion.limit && crate::combat::kh2_combo::holding(motion, state.tick)
            });
        if limit_holds && !flight.carried {
            let y = self
                .actors
                .get(id)
                .map_or(flight.y, |actor| actor.local_position().y);
            flight = Flight {
                ground: flight.ground,
                dodge_ready: flight.dodge_ready,
                ..Flight::carried(y)
            };
            state.flight = Some(flight.clone());
            self.kh2_set_state(id, state.clone());
        }
        // A carried lift does not land until it lets go. Down on the floor
        // the arc last met counts too: on a slope the floor can rise past it.
        let floor = self.kh2_floor(id, flight.ground).min(flight.ground);
        if !flight.carried && flight.t > 0.0 && flight.y >= floor && flight.descending() {
            return self.kh2_land(assets, id, data, random, state, kind);
        }
        let attacking = kind == 4 && state.motion.is_some();
        if attacking {
            return Ok(state);
        }
        if flight.motion != 0 && kind != 6 {
            // Something else took over the move (a hit reaction).
            flight.motion = 0;
        }
        let height = self.kh2_above_ground(id, flight.y);
        let next = match flight.motion {
            GLIDE | HOVER if !flight.glide_held || height < air.glide_end_height => {
                flight.launch(flight.y, 0.0, air.gravity);
                Some(FALL)
            }
            HOVER if length(flight.stick) > DEAD_STICK => Some(GLIDE),
            JUMP | DODGE if flight.t >= flight.period - FALL_LEAD => Some(FALL),
            RECOVER
                if data
                    .air_move(RECOVER)
                    .is_some_and(|current| flight.motion_tick >= current.length) =>
            {
                Some(FALL)
            }
            motion @ (FALL | GLIDE | HOVER)
                if data
                    .air_move(motion)
                    .is_some_and(|current| flight.motion_tick >= current.length) =>
            {
                Some(motion)
            }
            // After an air attack (its tail cut) or a hit reaction.
            0 if flight.t > 0.0 && (kind == 1 || (kind == 4 && state.motion.is_none())) => {
                Some(FALL)
            }
            _ => None,
        };
        if let Some(current) = air.air_move(flight.motion) {
            self.kh2_cues(id, &mut state, current.motion, flight.motion_tick);
            self.kh2_set_state(id, state.clone());
        }
        flight.motion_tick = flight.motion_tick.saturating_add(1);
        if let Some(motion) = next
            && let Some(chosen) = air.air_move(motion)
        {
            // The same motion again is a loop: it goes on from its return
            // frame.
            let lap = motion == flight.motion && chosen.lap > 0;
            state.flight = Some(flight.clone());
            state.lap = lap;
            self.kh2_set_state(id, state.clone());
            let started = self.kh2_air_motion(assets, id, chosen, random);
            state = self.kh2_state(id);
            state.lap = false;
            self.kh2_set_state(id, state.clone());
            if started {
                flight.motion = motion;
                flight.motion_tick = if lap { chosen.lap } else { 0 };
            }
            flight.dropped = false;
        }
        state = self.kh2_state(id);
        state.flight = Some(flight);
        self.kh2_set_state(id, state.clone());
        Ok(state)
    }

    /// The floor under Jack (y down), else the last one seen.
    fn kh2_floor(&self, id: ActorId, last: f32) -> f32 {
        self.actors
            .get(id)
            .map(|actor| actor.floor.last_height)
            .filter(|floor| *floor != crate::movement::FOLLOW_OFF_HEIGHT)
            .unwrap_or(last)
    }

    /// Jack touched down: the floor holds him again, and an air motion or
    /// air attack cuts to the landing motion.
    fn kh2_land(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        data: &Data,
        random: &mut EngineRandom,
        state: State,
        kind: u8,
    ) -> io::Result<State> {
        if state.open_hit.is_some() {
            self.kh2_close_hit(id)?;
        }
        if state.turning {
            self.battle_stop_rotation(id)?;
        }
        self.battle_kh2_air_ground(assets, id, false)?;
        let mut landed = State::default();
        if matches!(kind, 1 | 4 | 6)
            && let Some(land) = data.air.map(|air| air.land)
        {
            self.kh2_set_state(id, landed.clone());
            if self.kh2_air_motion(assets, id, land, random) {
                landed.defend = LAND;
            }
        }
        self.kh2_set_state(id, landed.clone());
        Ok(landed)
    }

    /// One frame of the arc for Jack: height from the curve (or the glide's
    /// descent) and the horizontal velocity, added to this frame's move so the
    /// battle collision resolves walls.
    pub(crate) fn kh2_air_move(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(air) = self.kh2_air() else {
            return Ok(());
        };
        let mut state = self.kh2_state(id);
        if let Some(run) = state.run {
            // Quick Run owns the move; while it floats the carried flight
            // below holds the height.
            if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) {
                let local = crate::dynamics::transform_direction(
                    &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                    [run.velocity[0], 0.0, run.velocity[1]],
                );
                actor.animation.root_delta = local;
                actor.animation.root_delta_world_space = false;
                actor.animation.root_delta_native_frame = true;
            }
            if state.flight.is_none() {
                return Ok(());
            }
        }
        let Some(mut flight) = state.flight.clone() else {
            return Ok(());
        };
        let attacking = self
            .battle
            .character(id)
            .is_some_and(|character| character.action.kind == 4)
            && state.motion.is_some();
        let taking_off = flight.t <= 0.0;
        let Some(position) = self.actors.get(id).map(|actor| actor.local_position()) else {
            return Ok(());
        };
        if taking_off {
            flight.t += 1.0;
            if flight.t >= 0.0 {
                // The arc starts here; the step below is its first tick.
                flight.t = 0.0;
                flight.base = position.y;
                flight.y = position.y;
                self.battle_kh2_air_ground(assets, id, true)?;
            } else {
                state.flight = Some(flight);
                self.kh2_set_state(id, state);
                return Ok(());
            }
        }
        // Letting go of the back button early ends the rise in a short hop.
        if !flight.jump_held
            && !flight.cut
            && matches!(flight.motion, JUMP | DODGE)
            && flight.t > CUT_FROM
            && flight.t < flight.period - FALL_LEAD
        {
            flight.launch(flight.y, air.cut_height, air.gravity);
            flight.cut = true;
        }
        let stick = (length(flight.stick) > DEAD_STICK)
            .then(|| unit(flight.stick))
            .flatten();
        let mut yaw = self.kh2_yaw(id);
        let gliding = matches!(flight.motion, GLIDE | HOVER);
        // The tick the combo processed this frame.
        // A run lets its carried flight go on its own tick.
        let held = state.run.is_some()
            || self.kh2_cast_height_held(id)
            || attacking
                && state
                    .motion
                    .and_then(|index| self.kh2_combo.as_ref()?.motions.get(usize::from(index)))
                    .is_some_and(|motion| {
                        crate::combat::kh2_combo::holding(motion, state.tick.saturating_sub(1))
                    });
        if flight.carried && !held {
            // The lift ends: on the floor Jack simply stands; above it he
            // falls from there.
            if self.kh2_above_ground(id, flight.y) <= 0.0 {
                state.flight = None;
                self.kh2_set_state(id, state);
                return self.battle_kh2_air_ground(assets, id, false);
            }
            flight.release(air.gravity, air.ledge_speed);
        }
        if flight.carried {
            // The motion's own move lifts Jack; the arc stays still.
            let mut lift = 0.0;
            if let Some(actor) = self.actors.get(id) {
                let mut local = actor.animation.root_delta;
                if actor.animation.root_delta_world_space {
                    local = crate::dynamics::transform_direction(
                        &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                        local,
                    );
                }
                flight.carry = crate::dynamics::transform_direction(&actor.world_matrix(), local);
                lift = local[1];
            }
            flight.y = position.y + lift;
        } else if gliding {
            if flight.motion == GLIDE
                && let Some(d) = stick
            {
                yaw = turn_toward(yaw, d[0].atan2(d[1]), air.glide_turn.to_radians());
            }
            let height = self.kh2_above_ground(id, flight.y);
            flight.glide(&air, flight.motion == GLIDE, yaw, height);
            flight.y += flight.descent;
        } else {
            // An attack's hold stops the arc while its clock runs on; the
            // motion's own rise moves Jack meanwhile.
            if held {
                flight.t += 1.0;
                if let Some(actor) = self.actors.get(id) {
                    let mut local = actor.animation.root_delta;
                    if actor.animation.root_delta_world_space {
                        local = crate::dynamics::transform_direction(
                            &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                            local,
                        );
                    }
                    flight.y += local[1];
                }
            } else {
                flight.step(air.gravity, air.max_fall);
            }
            let steering = !attacking && matches!(flight.motion, JUMP | FALL | DODGE | RECOVER | 0);
            match stick.filter(|_| steering) {
                Some(d) => {
                    let speed = if length(flight.stick) >= RUN_STICK {
                        air.run
                    } else {
                        air.walk
                    };
                    flight.steer(Some([d[0] * speed, d[1] * speed]));
                    yaw = turn_toward(yaw, d[0].atan2(d[1]), air.turn.to_radians());
                }
                None => flight.steer(None),
            }
        }
        if !attacking && (gliding || stick.is_some()) {
            self.kh2_face(id, yaw)?;
        }
        // Never below the floor. Moving down, the landing next frame starts
        // from it; still rising, the floor lifts the arc's base instead.
        let floor = self.kh2_floor(id, flight.ground);
        flight.ground = floor;
        if flight.y > floor {
            if flight.y < position.y {
                flight.base += floor - flight.y;
            } else {
                flight.t = flight.t.max(flight.period);
            }
            flight.y = floor;
        }
        let delta = [
            flight.velocity[0],
            flight.y - position.y,
            flight.velocity[1],
        ];
        flight.frame = flight.frame.wrapping_add(1);
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) {
            let local = crate::dynamics::transform_direction(
                &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                delta,
            );
            if actor.animation.root_delta_world_space {
                actor.animation.root_delta = crate::dynamics::transform_direction(
                    &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                    actor.animation.root_delta,
                );
            }
            // The arc owns the height: the motion's own vertical travel is
            // dropped.
            actor.animation.root_delta[1] = 0.0;
            for (lane, value) in actor.animation.root_delta.iter_mut().zip(local) {
                *lane += value;
            }
            actor.animation.root_delta_world_space = false;
            actor.animation.root_delta_native_frame = true;
        }
        state.flight = Some(flight);
        self.kh2_set_state(id, state);
        Ok(())
    }
}
