//! Mod feature `kh2-combo` in the field: Jack's growth moves outside battle.
//! Cross jumps or performs Aerial Dodge. Square kicks at rest, rolls or
//! dashes while moving and glides in the air. The jump's arc, levels and
//! values are the battle's; the moves play on field clips the mod adds.
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    combat::{
        kh2_abilities::Ability,
        kh2_casters::quick_run_caster,
        kh2_combo::{
            Air, DODGE, FALL, Flight, GLIDE, HOVER, JUMP, LAND, Move, ROLL, RUN, RUN_END, Run,
            State,
        },
    },
    pad::{self, Ps2PadState},
    placement::Posture,
};
use std::io;

/// The field clips (group 0) the mod adds for the moves.
const CLIP_JUMP: u32 = 12;
const CLIP_FALL: u32 = 13;
const CLIP_LAND: u32 = 14;
const CLIP_DODGE: u32 = 15;
const CLIP_GLIDE: u32 = 16;
const CLIP_HOVER: u32 = 17;
const CLIP_HIGH_JUMP: u32 = 18;
const CLIP_ROLL: u32 = 19;
const CLIP_RUN: u32 = 20;
const CLIP_RUN_END: u32 = 21;

/// Stick radius (of 90) past which the stick counts as pushed, and from which
/// the jump steers at run speed.
const STICK_DEAD: f32 = 15.0;
const STICK_RUN: f32 = 72.0;
/// Rise ticks before the top of the arc at which the fall starts.
const FALL_LEAD: f32 = 5.0;
const CUT_FROM: f32 = 6.0;
/// Frames the field's walk or idle blends in over when a KH2 clip ends.
const RETURN_BLEND: f32 = -8.0;

fn length(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn turn_toward(from: f32, to: f32, rate: f32) -> f32 {
    let mut delta = (to - from) % std::f32::consts::TAU;
    if delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    } else if delta < -std::f32::consts::PI {
        delta += std::f32::consts::TAU;
    }
    from + delta.clamp(-rate, rate)
}

/// Whether the clip running on `actor` is one of the KH2 field clips: one of
/// their numbers in the field set's slot they are played in. Other sets reuse
/// the numbers (Jack's climbing clips in slot 1 are 14 to 19).
fn kh2_clip_running(actor: &crate::actors::Actor) -> bool {
    let Some(running) = actor.anim.running() else {
        return false;
    };
    let field_slot = actor
        .animation_sets
        .iter()
        .position(|set| set.is_some_and(|set| set >> 10 == 1));
    field_slot == Some(usize::from(running.slot))
        && (CLIP_JUMP..=CLIP_RUN_END).contains(&(running.index & 0x00ff_ffff))
}

impl World {
    /// The field kick's button, also used by the touch overlay.
    pub fn field_kick_button(&self) -> u16 {
        if self.kh2_keyblade_equipped() {
            pad::SQUARE
        } else {
            pad::CROSS
        }
    }

    /// Kick is checked before growth moves. Leave Square to them during a
    /// jump, roll, run or landing, and use the same stick threshold as they do.
    pub(crate) fn field_kick_pressed(&self, pad: Ps2PadState) -> bool {
        if pad.pressed & (pad::CROSS | pad::SQUARE) == 0 {
            return false;
        }
        if self.field_kick_button() == pad::CROSS {
            return pad.pressed & pad::CROSS != 0;
        }
        pad.pressed & (pad::CROSS | pad::SQUARE) == pad::SQUARE
            && self
                .application
                .kh2_field
                .as_ref()
                .is_none_or(|state| state.flight.is_none() && state.defend == 0)
            && crate::world::stick_rotate::stick_polar(pad.native_stick_position()).1 <= STICK_DEAD
    }

    /// A KH2 air move or landing is running on Jack in the field.
    pub(crate) fn kh2_field_busy(&self) -> bool {
        self.application.kh2_field.as_ref().is_some_and(|state| {
            state.flight.is_some() || matches!(state.defend, LAND | RUN | RUN_END)
        })
    }

    /// The blend the field's own walk or idle takes over from a KH2 clip
    /// still on Jack. The field's table cuts straight back from a finished
    /// direct clip, so the request carries its own blend.
    pub(crate) fn kh2_field_return_blend(&self, id: ActorId) -> Option<f32> {
        let actor = self.actors.get(id)?;
        (actor.animation.direct_motion_count != 0 && kh2_clip_running(actor))
            .then_some(RETURN_BLEND)
    }

    /// Whether one of the KH2 field clips is playing on actor `id`.
    pub(crate) fn kh2_field_clip_on(&self, id: ActorId) -> bool {
        self.actors
            .get(id)
            .is_some_and(|actor| actor.number == 1 && kh2_clip_running(actor))
    }

    /// Whether a KH2 move holds actor `id` off the ground: a jump, glide or
    /// fall, or a Quick Run floating over a drop. A run on its floor is not.
    pub(crate) fn kh2_field_aloft(&self, id: ActorId) -> bool {
        let Some(flight) = self
            .application
            .kh2_field
            .as_ref()
            .and_then(|state| state.flight.as_ref())
        else {
            return false;
        };
        if self.actors.get(id).is_none_or(|actor| actor.number != 1) {
            return false;
        }
        self.kh2_field_above_ground(id, flight.y) > 1.0 || self.kh2_field_state().run.is_none()
    }

    /// [`Self::kh2_field_aloft`] for the current hero.
    pub(crate) fn kh2_field_hero_aloft(&self) -> bool {
        self.application.kh2_field.is_some()
            && self
                .actors
                .find_any_variant(u32::from(self.policy.current_character))
                .is_some_and(|id| self.kh2_field_aloft(id))
    }

    /// Whether Jack is in a field jump.
    pub(crate) fn kh2_field_airborne(&self) -> bool {
        self.application
            .kh2_field
            .as_ref()
            .is_some_and(|state| state.flight.is_some())
    }

    fn kh2_field_state(&self) -> State {
        self.application.kh2_field.clone().unwrap_or_default()
    }

    fn kh2_field_set_state(&mut self, state: State) {
        self.application.kh2_field = (state != State::default()).then_some(state);
    }

    /// Plays field clip `clip` once on Jack, as the kick plays its clip.
    fn kh2_field_clip(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        clip: u32,
        blend: Option<f32>,
    ) -> io::Result<bool> {
        self.kh2_field_clip_from(assets, id, clip, blend, 0.0)
    }

    /// Plays field clip `clip` once on Jack from tick `start`.
    fn kh2_field_clip_from(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        clip: u32,
        blend: Option<f32>,
        start: f32,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(false);
        };
        let Some(file) = actor.file else {
            return Ok(false);
        };
        let Some((slot, set)) = actor
            .animation_sets
            .iter()
            .enumerate()
            .find_map(|(slot, set)| set.filter(|set| set >> 10 == 1).map(|set| (slot, set)))
        else {
            return Ok(false);
        };
        if assets.field_action_present(file.disk, set, clip as u8)? != Some(true) {
            return Ok(false);
        }
        // A direct motion plays the added clip itself, moving Jack by its root
        // travel; the field's own walk and idle come back when it ends.
        Ok(self.animation.park_direct(
            &mut self.actors,
            id,
            crate::complement::AnimationRequest {
                index: clip,
                slot: slot as u8,
                behaviour: 1 | crate::complement::behaviour::POSITION_DIFFER,
                repeats: 0,
                play_speed: 1.0,
                blend: blend.unwrap_or(-4.0),
                start_frame: start,
                ..Default::default()
            },
        ))
    }

    fn kh2_field_face(&mut self, id: ActorId, yaw: f32) {
        if let Some(actor) = self.actors.get_mut(id) {
            let posture = Posture::from_yaw(yaw);
            actor.rotate.set_chara_posture_smooth(posture);
            actor.rotate.set_chara_posture(posture);
            actor.placement.posture = posture;
        }
    }

    /// The air move's clip and timing: Jack's jump clip is High Jump's while
    /// it is on.
    fn kh2_field_move_clip(&self, air: &Air, motion: u8) -> Option<(u32, Move, Option<f32>)> {
        let high = self.kh2_abilities().value(Ability::HighJump) > 0;
        Some(match motion {
            JUMP if high => (CLIP_HIGH_JUMP, air.high_jump.unwrap_or(air.jump), None),
            JUMP => (CLIP_JUMP, air.jump, None),
            FALL => (CLIP_FALL, air.fall, Some(-8.0)),
            DODGE => (CLIP_DODGE, air.dodge, None),
            GLIDE => (CLIP_GLIDE, air.glide, Some(-16.0)),
            HOVER => (CLIP_HOVER, air.hover, Some(-16.0)),
            _ => return None,
        })
    }

    /// One field frame of Jack's pad: the moves' buttons, then the air and
    /// roll states. `yaw` and `radius` are the stick's world heading and
    /// radius as field control read them; `allowed` is the kick's own gate
    /// (no talk, window, fade or lockout).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn kh2_field_control(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        pad: Ps2PadState,
        yaw: f32,
        radius: f32,
        allowed: bool,
    ) -> io::Result<()> {
        let Some(air) = self.kh2_air() else {
            return Ok(());
        };
        if self.actors.get(id).is_none_or(|actor| actor.number != 1) {
            return Ok(());
        }
        self.application.kh2_field_free = allowed;
        // MP Charge runs on outside battles too.
        self.kh2_mp_tick();
        // A new map (an exit taken in the air) ends the jump where it was.
        let current = self.kh2_field_state();
        if current != State::default() && current.map != self.map.displayed {
            if current.flight.is_some() {
                self.battle_kh2_air_ground(assets, id, false)?;
            }
            self.kh2_field_set_state(State::default());
        }
        let abilities = self.kh2_abilities();
        let pushed = pad.connected && radius > STICK_DEAD;
        let stick = if pushed {
            let scale = (radius / 90.0).min(1.0);
            [yaw.sin() * scale, yaw.cos() * scale]
        } else {
            [0.0; 2]
        };
        let mut state = self.kh2_field_state();
        if state != State::default() {
            state.square_held = allowed && pad.held & pad::SQUARE != 0;
        }
        if let Some(flight) = state.flight.as_mut() {
            flight.stick = stick;
            flight.jump_held = allowed && pad.held & pad::CROSS != 0;
            flight.glide_held = allowed && pad.held & pad::SQUARE != 0;
        }
        self.kh2_field_set_state(state.clone());

        // A floating run takes no jump, dodge or glide.
        let floating = state.run.is_some() && state.flight.is_some();
        if allowed && !floating && pad.pressed & pad::CROSS != 0 {
            match state.flight.as_ref() {
                Some(flight) => {
                    let past = self
                        .kh2_field_move_clip(&air, flight.motion)
                        .is_none_or(|(_, current, _)| flight.motion_tick >= current.cancel);
                    if abilities.value(Ability::AerialDodge) > 0
                        && flight.dodge_ready
                        && flight.t > 0.0
                        && past
                        && self.kh2_field_clip(assets, id, CLIP_DODGE, None)?
                    {
                        let mut state = self.kh2_field_state();
                        let flight = state.flight.as_mut().expect("checked above");
                        flight.launch(flight.y, air.dodge_height, air.gravity);
                        flight.velocity = if pushed {
                            [yaw.sin() * air.dodge_speed, yaw.cos() * air.dodge_speed]
                        } else {
                            [0.0; 2]
                        };
                        flight.dodge_ready = false;
                        flight.motion = DODGE;
                        flight.motion_tick = 0;
                        self.kh2_field_set_state(state);
                        if pushed {
                            self.kh2_field_face(id, yaw);
                        }
                    }
                }
                None if state.defend == 0 || self.kh2_field_past_cancel(&air, &state) => {
                    let (clip, _, _) = self
                        .kh2_field_move_clip(&air, JUMP)
                        .expect("the jump has a clip");
                    if self.kh2_field_clip(assets, id, clip, None)? {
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
                        let speed = if radius >= STICK_RUN {
                            air.run
                        } else {
                            air.walk
                        };
                        flight.velocity = if pushed {
                            [yaw.sin() * speed, yaw.cos() * speed]
                        } else {
                            [0.0; 2]
                        };
                        self.kh2_field_set_state(State {
                            flight: Some(flight),
                            map: self.map.displayed,
                            ..State::default()
                        });
                    }
                }
                None => {}
            }
        }
        if allowed && !floating && pad.pressed & pad::SQUARE != 0 {
            let state = self.kh2_field_state();
            match state.flight.as_ref() {
                Some(flight) => {
                    let height = self.kh2_field_above_ground(id, flight.y);
                    if abilities.value(Ability::Glide) > 0
                        && flight.t > 0.0
                        && !matches!(flight.motion, GLIDE | HOVER)
                        && height > air.glide_min_height
                    {
                        let (motion, clip) = if pushed {
                            (GLIDE, CLIP_GLIDE)
                        } else {
                            (HOVER, CLIP_HOVER)
                        };
                        if self.kh2_field_clip(assets, id, clip, Some(-16.0))? {
                            let mut state = self.kh2_field_state();
                            let flight = state.flight.as_mut().expect("checked above");
                            flight.motion = motion;
                            flight.motion_tick = 0;
                            flight.glide_held = true;
                            // The glide's frame starts with it.
                            flight.frame = 0;
                            self.kh2_field_set_state(state);
                        }
                    }
                }
                // Without Dodge Roll, a moving Square is Quick Run.
                None if pushed
                    && abilities.value(Ability::DodgeRoll) == 0
                    && (state.defend == 0 || self.kh2_field_past_cancel(&air, &state)) =>
                {
                    self.kh2_field_quick_run(assets, id, yaw)?;
                }
                None if pushed
                    && abilities.value(Ability::DodgeRoll) > 0
                    && (state.defend == 0 || self.kh2_field_past_cancel(&air, &state)) =>
                {
                    if self.kh2_field_clip(assets, id, CLIP_ROLL, Some(0.0))? {
                        self.kh2_field_face(id, yaw);
                        self.kh2_field_set_state(State {
                            defend: ROLL,
                            map: self.map.displayed,
                            ..State::default()
                        });
                    }
                }
                None => {}
            }
        }
        let restarted = self.kh2_voices_begin(id);
        let result = self.kh2_field_tick(assets, id, &air, pushed);
        self.kh2_voices_end(id, restarted);
        result
    }

    /// Jack walked off a drop the floor no longer holds him over: KH2's fall
    /// from where he is, keeping his walk's speed up to the ledge speed.
    pub(crate) fn kh2_field_ledge_fall(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        velocity: [f32; 2],
    ) -> io::Result<()> {
        let Some(air) = self.kh2_air() else {
            return Ok(());
        };
        let Some(y) = self.actors.get(id).map(|actor| actor.local_position().y) else {
            return Ok(());
        };
        let mut flight = Flight {
            ground: y,
            dodge_ready: true,
            motion: FALL,
            ..Flight::default()
        };
        flight.launch(y, 0.0, air.gravity);
        let speed = length(velocity);
        let k = if speed > air.ledge_speed && speed > 0.0 {
            air.ledge_speed / speed
        } else {
            1.0
        };
        flight.velocity = [velocity[0] * k, velocity[1] * k];
        // The floor gave way: the fall motion blends in over 16 frames.
        self.kh2_field_clip(assets, id, CLIP_FALL, Some(-16.0))?;
        self.kh2_field_set_state(State {
            flight: Some(flight),
            map: self.map.displayed,
            ..State::default()
        });
        self.battle_kh2_air_ground(assets, id, true)
    }

    /// A roll, run or landing past its cancel tick.
    fn kh2_field_past_cancel(&self, air: &Air, state: &State) -> bool {
        let current = match state.defend {
            LAND => Some(air.land),
            _ => self
                .kh2_combo
                .as_ref()
                .and_then(|data| data.move_for(state.defend)),
        };
        current.is_none_or(|current| state.defend_tick >= current.cancel)
    }

    /// Quick Run in the field along heading `yaw`, at Jack's level. Returns
    /// whether it started.
    fn kh2_field_quick_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        yaw: f32,
    ) -> io::Result<bool> {
        let Some(level) = self
            .kh2_combo
            .as_ref()
            .and_then(|data| data.quick_run_for(&self.kh2_abilities()))
        else {
            return Ok(false);
        };
        if !self.kh2_field_clip(assets, id, CLIP_RUN, Some(0.0))? {
            return Ok(false);
        }
        self.kh2_field_face(id, yaw);
        // The run floats: a carried flight keeps Jack's height over drops.
        let y = self
            .actors
            .get(id)
            .map_or(0.0, |actor| actor.local_position().y);
        self.battle_kh2_air_ground(assets, id, true)?;
        self.kh2_field_set_state(State {
            defend: RUN,
            run: Some(Run::start([yaw.sin(), yaw.cos()], level)),
            flight: Some(Flight::carried(y)),
            // Square started it, so it is held.
            square_held: true,
            map: self.map.displayed,
            ..State::default()
        });
        // From the second level the run starts an effect round Jack.
        if let Some(caster) = quick_run_caster(self.kh2_abilities().value(Ability::QuickRun))
            && let Some(clip) = self.kh2_start_body_caster(id, caster)
            && let Some(at) = self.kh2_voice_place(id)
        {
            let mut state = self.kh2_field_state();
            self.kh2_sound(&mut state, clip, Some(at));
            self.kh2_field_set_state(state);
        }
        Ok(true)
    }

    /// The air moves' changes (fall near the top, loops, glide ends) and the
    /// landing; a roll or landing runs out on its own clip.
    fn kh2_field_tick(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        air: &Air,
        pushed: bool,
    ) -> io::Result<()> {
        let mut state = self.kh2_field_state();
        // The stick past the landing's cancel tick ends it: the field's own
        // walk takes over instead of waiting out the clip.
        if state.defend == LAND && pushed && state.defend_tick >= air.land.cancel {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.animation.direct_motion_count = 0;
            }
            self.kh2_field_set_state(State {
                sound: state.sound,
                ..State::default()
            });
            return Ok(());
        }
        if state.defend != 0 {
            let data = self.kh2_combo.clone();
            let moves = air.quick_run;
            // Dodge Roll's quick-run check: Square still held turns it into
            // Quick Run along the roll.
            if state.defend == ROLL
                && moves.and_then(|moves| moves.from_roll) == Some(state.defend_tick)
                && state.square_held
                && self.kh2_abilities().value(Ability::QuickRun) > 0
            {
                let yaw = self
                    .actors
                    .get(id)
                    .map_or(0.0, |actor| actor.local_posture().yaw);
                if self.kh2_field_quick_run(assets, id, yaw)? {
                    return Ok(());
                }
            }
            // Quick Run: the hold runs down while Square stays held; when it
            // ends the slow-down plays, and its float ends in a fall.
            if let Some(mut run) = state.run {
                let ended = run.tick(state.square_held);
                state.run = Some(run);
                let float_end = moves.map_or(0, |moves| moves.float_end);
                if let Some(mut flight) = state
                    .flight
                    .clone()
                    .filter(|_| !state.run_floating(float_end))
                {
                    // Gravity takes Jack again: the run ends in a fall from
                    // where he is with its last move, which lands at once on
                    // a floor.
                    flight.release(air.gravity, air.ledge_speed);
                    if self.kh2_field_clip(assets, id, CLIP_FALL, Some(-16.0))? {
                        flight.motion = FALL;
                    }
                    self.kh2_field_set_state(State {
                        flight: Some(flight),
                        sound: state.sound,
                        map: self.map.displayed,
                        ..State::default()
                    });
                    return Ok(());
                }
                if ended
                    && state.defend == RUN
                    && self.kh2_field_clip(assets, id, CLIP_RUN_END, Some(0.0))?
                {
                    state.defend = RUN_END;
                    state.defend_tick = 0;
                }
            }
            let current = match state.defend {
                LAND => Some(air.land),
                _ => data.and_then(|data| data.move_for(state.defend)),
            };
            let length = current.map_or(0, |current| current.length);
            if let Some(current) = current {
                let tick = state.defend_tick;
                self.kh2_cues(id, &mut state, current.motion, tick);
            }
            state.defend_tick = state.defend_tick.saturating_add(1);
            if state.defend_tick >= length {
                state = State {
                    sound: state.sound,
                    ..State::default()
                };
            }
            self.kh2_field_set_state(state);
            return Ok(());
        }
        let Some(mut flight) = state.flight.clone() else {
            return Ok(());
        };
        // Down on the floor the arc last met, or on the one under him now: on
        // a slope the step's floor can rise past the arc's clamped height.
        let floor = self.kh2_field_floor(id, flight.ground).min(flight.ground);
        if flight.t > 0.0 && flight.y >= floor && flight.descending() {
            self.battle_kh2_air_ground(assets, id, false)?;
            let landed = self.kh2_field_clip(assets, id, CLIP_LAND, None)?;
            self.kh2_field_set_state(State {
                defend: if landed { LAND } else { 0 },
                map: self.map.displayed,
                ..State::default()
            });
            return Ok(());
        }
        let height = self.kh2_field_above_ground(id, flight.y);
        // The field's own walk or idle took over once the move's clip ran out
        // early (a faster clip rate ends it before the arc's turn).
        let clip_gone = flight.motion_tick > 0
            && self
                .kh2_field_move_clip(air, flight.motion)
                .is_some_and(|(clip, _, _)| {
                    self.actors.get(id).is_none_or(|actor| {
                        !kh2_clip_running(actor)
                            || actor
                                .anim
                                .running()
                                .is_none_or(|running| running.index & 0x00ff_ffff != clip)
                    })
                });
        let next = match flight.motion {
            GLIDE | HOVER if !flight.glide_held || height < air.glide_end_height => {
                flight.launch(flight.y, 0.0, air.gravity);
                Some(FALL)
            }
            HOVER if length(flight.stick) > 0.0 => Some(GLIDE),
            JUMP | DODGE if clip_gone || flight.t >= flight.period - FALL_LEAD => Some(FALL),
            motion @ (FALL | GLIDE | HOVER)
                if clip_gone
                    || self
                        .kh2_field_move_clip(air, motion)
                        .is_some_and(|(_, current, _)| flight.motion_tick >= current.length) =>
            {
                Some(motion)
            }
            _ => None,
        };
        if let Some((_, current, _)) = self.kh2_field_move_clip(air, flight.motion) {
            self.kh2_cues(id, &mut state, current.motion, flight.motion_tick);
        }
        flight.motion_tick = flight.motion_tick.saturating_add(1);
        if let Some(motion) = next
            && let Some((clip, chosen, blend)) = self.kh2_field_move_clip(air, motion)
        {
            // The same motion again is a loop: it goes on from its return
            // frame without a blend.
            let lap = motion == flight.motion && chosen.lap > 0;
            let (blend, start) = if lap {
                (Some(0.0), f32::from(chosen.lap))
            } else {
                (blend, 0.0)
            };
            if self.kh2_field_clip_from(assets, id, clip, blend, start)? {
                flight.motion = motion;
                flight.motion_tick = if lap { chosen.lap } else { 0 };
            }
        }
        // Takeoff: the floor stops holding Jack.
        if flight.t <= 0.0 && flight.t + 1.0 > 0.0 {
            self.battle_kh2_air_ground(assets, id, true)?;
        }
        state.flight = Some(flight);
        self.kh2_field_set_state(state);
        Ok(())
    }

    fn kh2_field_floor(&self, id: ActorId, last: f32) -> f32 {
        self.actors
            .get(id)
            .map(|actor| actor.floor.last_height)
            .filter(|floor| *floor != crate::movement::FOLLOW_OFF_HEIGHT)
            .unwrap_or(last)
    }

    fn kh2_field_above_ground(&self, id: ActorId, y: f32) -> f32 {
        self.actors
            .get(id)
            .map(|actor| actor.floor.last_height)
            .filter(|floor| *floor != crate::movement::FOLLOW_OFF_HEIGHT)
            .map_or(0.0, |floor| floor - y)
    }

    /// One frame of the arc for Jack in the field, added to the frame's move
    /// before the field collision so walls still stop him. The arc owns his
    /// height and his travel while he is in the air.
    ///
    /// While something else holds Jack (an event, a window, a forced move),
    /// he stops steering and gliding and drops straight down, keeping his
    /// own clip's travel, and the jump ends where he lands.
    pub(crate) fn kh2_field_move(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let free = std::mem::take(&mut self.application.kh2_field_free);
        if self.actors.get(id).is_none_or(|a| a.number != 1) {
            return Ok(());
        }
        // No KH2 move holds Jack, yet one left him lifted (its landing was
        // refused): ground him now, or he stays in the hover.
        if self.application.kh2_field.is_none()
            && self.battle.character(id).is_none()
            && self
                .application
                .kh2_lifted
                .iter()
                .any(|(actor, _, _)| *actor == id)
        {
            self.battle_kh2_air_ground(assets, id, false)?;
        }
        if !free && !self.kh2_field_airborne() {
            self.kh2_field_release(id);
            return Ok(());
        }
        if !self.kh2_field_airborne() {
            // Quick Run on the floor.
            if let Some(run) = self.kh2_field_state().run {
                self.kh2_field_run_move(id, run);
            }
            return Ok(());
        }
        if self.kh2_field_state().map != self.map.displayed {
            // A new map (an exit or an event taken in the air) ends the
            // flight where it stands: the floor holds Jack again and the air
            // clip lets the map's own motions through.
            self.battle_kh2_air_ground(assets, id, false)?;
            if let Some(actor) = self.actors.get_mut(id) {
                actor.animation.direct_motion_count = 0;
            }
            self.kh2_field_set_state(State::default());
            return Ok(());
        }
        let Some(air) = self.kh2_air() else {
            return Ok(());
        };
        if !free {
            return self.kh2_field_held(assets, id, &air);
        }
        if let Some(run) = self.kh2_field_state().run {
            // A floating run.
            self.kh2_field_run_move(id, run);
            return Ok(());
        }
        self.kh2_field_arc(id, &air);
        Ok(())
    }

    /// Something else holds Jack on the ground (an event, a window): a
    /// landing or roll ends, and a KH2 clip left on him gives way to the
    /// holder's own motions.
    fn kh2_field_release(&mut self, id: ActorId) {
        let state = self.kh2_field_state();
        if state.defend != 0 {
            self.kh2_field_set_state(State {
                sound: state.sound,
                ..State::default()
            });
        }
        // A KH2 clip still running, or one the holder stopped without
        // closing its count, which would refuse every motion after it.
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        if actor.animation.direct_motion_count == 0 {
            return;
        }
        let kh2_clip = kh2_clip_running(actor);
        match actor.anim.running() {
            Some(running) if kh2_clip => {
                actor.animation.direct_motion_count = 0;
                // The field's motions only follow on from its own: the idle
                // takes the KH2 clip's place, and the holder's request plays
                // on from there.
                let slot = running.slot;
                self.animation.park(
                    &mut self.actors,
                    id,
                    crate::complement::AnimationRequest {
                        index: 1,
                        slot,
                        behaviour: crate::complement::behaviour::REPLACE,
                        repeats: -1,
                        play_speed: 1.0,
                        blend: -8.0,
                        ..Default::default()
                    },
                );
            }
            None if actor.animation.field_immediate.is_some() => {
                actor.animation.direct_motion_count = 0;
            }
            _ => {}
        }
    }

    /// Quick Run's frame: its velocity moves Jack; while it floats the
    /// carried flight holds his height, lifted only by a rising floor.
    fn kh2_field_run_move(&mut self, id: ActorId, run: Run) {
        let mut state = self.kh2_field_state();
        let Some(position) = self.actors.get(id).map(|actor| actor.local_position()) else {
            return;
        };
        let mut rise = 0.0;
        if let Some(flight) = state.flight.as_mut() {
            let floor = self.kh2_field_floor(id, flight.ground);
            flight.ground = floor;
            flight.carry = [run.velocity[0], 0.0, run.velocity[1]];
            flight.y = flight.y.min(floor);
            rise = flight.y - position.y;
        }
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) {
            actor.animation.root_delta = crate::dynamics::transform_direction(
                &crate::dynamics::inverse_rotate(&actor.world_matrix()),
                [run.velocity[0], rise, run.velocity[1]],
            );
            actor.animation.root_delta_world_space = false;
            actor.animation.root_delta_native_frame = true;
        }
        self.kh2_field_set_state(state);
    }

    /// Jack's held fall: no steering, no glide, the arc's height only.
    fn kh2_field_held(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        air: &Air,
    ) -> io::Result<()> {
        let mut state = self.kh2_field_state();
        let Some(mut flight) = state.flight.clone() else {
            return Ok(());
        };
        let Some(position) = self.actors.get(id).map(|actor| actor.local_position()) else {
            return Ok(());
        };
        if flight.t < 0.0 {
            // Not yet off the ground: the jump never starts.
            self.kh2_field_set_state(State::default());
            return Ok(());
        }
        state.run = None;
        state.defend = 0;
        flight.carried = false;
        flight.stick = [0.0; 2];
        flight.velocity = [0.0; 2];
        flight.jump_held = false;
        flight.glide_held = false;
        if flight.motion != FALL {
            if matches!(flight.motion, GLIDE | HOVER) || !flight.descending() {
                flight.launch(flight.y, 0.0, air.gravity);
            }
            flight.motion = FALL;
            flight.motion_tick = 0;
        }
        // A KH2 clip still on Jack carries no travel of its own here: the run
        // and glide moved him by their velocity, not the clip's, so its root
        // travel would carry him on where the holder stopped him.
        let kh2_clip = self.actors.get(id).is_some_and(kh2_clip_running);
        // The holder's motions play from its first frame, not after the fall.
        self.kh2_field_release(id);
        flight.step(air.gravity, air.max_fall);
        let floor = self.kh2_field_floor(id, flight.ground);
        flight.ground = floor;
        let landed = flight.y >= floor;
        if landed {
            flight.y = floor;
        }
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) {
            let to_local = crate::dynamics::inverse_rotate(&actor.world_matrix());
            let mut delta = actor.animation.root_delta;
            if actor.animation.root_delta_world_space {
                delta = crate::dynamics::transform_direction(&to_local, delta);
            }
            if kh2_clip {
                delta = [0.0; 3];
            }
            let rise =
                crate::dynamics::transform_direction(&to_local, [0.0, flight.y - position.y, 0.0]);
            actor.animation.root_delta = std::array::from_fn(|lane| delta[lane] + rise[lane]);
            actor.animation.root_delta_world_space = false;
            actor.animation.root_delta_native_frame = true;
        }
        if landed {
            self.battle_kh2_air_ground(assets, id, false)?;
            self.kh2_field_set_state(State::default());
        } else {
            flight.motion_tick = flight.motion_tick.saturating_add(1);
            state.flight = Some(flight);
            self.kh2_field_set_state(state);
        }
        Ok(())
    }

    /// The arc's frame while Jack has control.
    fn kh2_field_arc(&mut self, id: ActorId, air: &Air) {
        let mut state = self.kh2_field_state();
        let Some(mut flight) = state.flight.clone() else {
            return;
        };
        let Some((position, mut yaw)) = self
            .actors
            .get(id)
            .map(|actor| (actor.local_position(), actor.local_posture().yaw))
        else {
            return;
        };
        if flight.t < 0.0 {
            flight.t += 1.0;
            if flight.t >= 0.0 {
                flight.t = 0.0;
                flight.base = position.y;
                flight.y = position.y;
            } else {
                state.flight = Some(flight);
                self.kh2_field_set_state(state);
                return;
            }
        }
        if !flight.jump_held
            && !flight.cut
            && matches!(flight.motion, JUMP | DODGE)
            && flight.t > CUT_FROM
            && flight.t < flight.period - FALL_LEAD
        {
            flight.launch(flight.y, air.cut_height, air.gravity);
            flight.cut = true;
        }
        let stick = (length(flight.stick) > 0.0).then(|| {
            let l = length(flight.stick);
            [flight.stick[0] / l, flight.stick[1] / l]
        });
        let gliding = matches!(flight.motion, GLIDE | HOVER);
        if gliding {
            if flight.motion == GLIDE
                && let Some(d) = stick
            {
                yaw = turn_toward(yaw, d[0].atan2(d[1]), air.glide_turn.to_radians());
            }
            let height = self.kh2_field_above_ground(id, flight.y);
            flight.glide(air, flight.motion == GLIDE, yaw, height);
            flight.y += flight.descent;
        } else {
            flight.step(air.gravity, air.max_fall);
            match stick {
                Some(d) => {
                    let speed = if length(flight.stick) >= STICK_RUN / 90.0 {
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
        flight.frame = flight.frame.wrapping_add(1);
        if gliding || stick.is_some() {
            self.kh2_field_face(id, yaw);
        }
        let floor = self.kh2_field_floor(id, flight.ground);
        flight.ground = floor;
        if flight.y > floor {
            flight.y = floor;
            flight.t = flight.t.max(flight.period);
        }
        let delta = [
            flight.velocity[0],
            flight.y - position.y,
            flight.velocity[1],
        ];
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| actor.data_attached) {
            let to_local = crate::dynamics::inverse_rotate(&actor.world_matrix());
            if actor.animation.root_delta_world_space {
                actor.animation.root_delta =
                    crate::dynamics::transform_direction(&to_local, actor.animation.root_delta);
            }
            // In the air the arc owns the move: the clip's own travel is dropped.
            actor.animation.root_delta = crate::dynamics::transform_direction(&to_local, delta);
            actor.animation.root_delta_world_space = false;
            actor.animation.root_delta_native_frame = true;
        }
        state.flight = Some(flight);
        self.kh2_field_set_state(state);
    }
}
