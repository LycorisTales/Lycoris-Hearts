use super::ground_type_effects::{GroundContext, GroundType};
use super::{EventAssets, World, audio};
use crate::actors::ActorId;
use std::io;

const FOOT_NODES: [[u8; crate::animation_driver::TRACK_NAME_BYTES]; 4] = [
    *b"FootBox_L1\0\0\0\0\0\0",
    *b"FootBox_R1\0\0\0\0\0\0",
    *b"FootBox_L2\0\0\0\0\0\0",
    *b"FootBox_R2\0\0\0\0\0\0",
];
const CONTACT_DISTANCE: f32 = 3.0;
const RUN_SPEED: f32 = 8.0;
/// The ground-effect warm-up a placement sets: Runs the ground effects spend
/// before any foot test.
const INHIBITION_WARMUP: u8 = 3;

/// Every placement calls this: the map's hero placement and the script
/// position commands. The last floor height becomes -1e7 (void), and the
/// ground effects get three resting Runs and an empty foot history. A foot
/// left airborne by the previous pose therefore cannot "land" at the new
/// position and play a step.
pub(super) fn inhibition_character(actor: &mut crate::actors::Actor) {
    actor.floor.last_height = crate::movement::FOLLOW_OFF_HEIGHT;
    actor.ground_airborne_mask = 0;
    actor.ground_effect_warmup = INHIBITION_WARMUP;
}

/// Whether the move's fall control is in a jump or fall section (2..6). Those
/// sections drop the 4-bit foot history like a lost floor contact, so a foot
/// that left the ground in a jump or fall cannot sound on landing.
fn jumping_or_falling(actor: &crate::actors::Actor) -> bool {
    actor
        .fall
        .as_ref()
        .is_some_and(|fall| (2..=6).contains(&fall.section))
}

/// The current world position and local yaw, captured once before audio and
/// effect callbacks can alter actor state.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct GroundEffectOrigin {
    pub position: crate::placement::Vector3,
    pub posture: crate::placement::Posture,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Candidate {
    actor: ActorId,
    previous: u8,
    /// Attribute byte +0x0B bit 6 clear: the landing plays its sound.
    sound: bool,
    surface: u8,
    gait: u8,
    speed: f32,
    height_window: f32,
    feet: [Option<[f32; 3]>; 4],
    context: GroundContext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ContactResult {
    airborne: u8,
    landed: u8,
}

fn contact_transitions(
    previous: u8,
    feet: [Option<[f32; 3]>; 4],
    heights: [Option<f32>; 4],
) -> ContactResult {
    let mut airborne = previous & 0x0f;
    let mut landed = 0u8;
    for lane in 0..4 {
        let bit = 1u8 << lane;
        let Some(foot) = feet[lane] else {
            continue;
        };
        let Some(height) = heights[lane] else {
            airborne |= bit;
            continue;
        };

        if previous & bit != 0 && (foot[1] - (height - 1.0)).abs() < CONTACT_DISTANCE {
            landed |= bit;
            airborne &= !bit;
        }
    }
    ContactResult { airborne, landed }
}

fn footstep_id(surface: u8, gait: u8, speed: f32) -> Option<u32> {
    let surface = surface.checked_sub(1)?;
    Some(u32::from(gait & 7) + 12 * u32::from(surface) + if speed >= RUN_SPEED { 6 } else { 0 })
}

impl World {
    /// View culling makes the matrices of every drawn character's nodes. The
    /// foot nodes' world positions are kept for the next ground effect Run;
    /// a hidden or halted handler keeps the ones it was last made with.
    pub(super) fn make_ground_feet(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let ids: Vec<ActorId> = self
            .actors
            .iter()
            .filter(|actor| {
                actor.ground_effect_enabled
                    && actor.data_attached
                    && actor.clone_of.is_none()
                    && actor.attributes.is_some_and(|facts| facts.ground_effect)
                    && actor.display_manager_runs()
            })
            .map(|actor| actor.id)
            .collect();
        for id in ids {
            let mut feet = [None; 4];
            for (lane, name) in FOOT_NODES.iter().enumerate() {
                feet[lane] = self
                    .position_character_matrix(
                        assets,
                        id,
                        crate::commands::actor_semantics::NodeName::Inline(*name),
                        &mut Vec::new(),
                    )?
                    .map(|matrix| [matrix[0][3], matrix[1][3], matrix[2][3]]);
            }
            if let Some(actor) = self.actors.get_mut(id) {
                actor.ground_feet_made = feet;
            }
        }
        Ok(())
    }

    /// The character effect stage runs at priority 0x6800, before the option
    /// (0x7000), collision (0x8000) and reflect (0x9000) stages, for each
    /// actor that passes the walk's check. Its priority word 0x70006800 also
    /// withholds it from a clipped-out character with no clone chain (mask bit
    /// 0x20000000). The game's own walk covers that in its check and passes `only`; the
    /// stage walk tests it here.
    pub(super) fn ground_effects_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        sync: f32,
        only: Option<ActorId>,
    ) -> io::Result<()> {
        // The outer manager rejects these modes before running the ground
        // effects, including their disabled-water cleanup.
        if matches!(self.background_mode_low6(), 3..=8) {
            return Ok(());
        }
        self.collect_stage_actors(only);
        let ids = self.stage_ids.clone();
        for id in ids {
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            if only.is_none() && actor.clip_out_skips_managers() {
                continue;
            }
            if !actor.ground_effect_enabled {
                // This precedes the inner background/collision/warm-up gates.
                self.release_ground_water_effect(assets, interpreter.as_deref_mut(), id)?;
                continue;
            }
            if self.map.slots.slots()[0].status == 0x2000
                || self.map.data_map().is_none()
                || !actor.collision_present
            {
                continue;
            }
            if actor.ground_effect_warmup != 0 {
                self.actors.get_mut(id).unwrap().ground_effect_warmup -= 1;
                continue;
            }
            let origin = self.ground_effect_origin(assets, id)?;
            // Foot audio, the landing and entry splash precede persistent
            // water, the wake and the navigator pulse. All share the
            // pre-reflect differ.
            let contexts = self.ground_effect_audio_stage_selected(
                assets,
                interpreter.as_deref_mut(),
                sync,
                Some(id),
                Some(origin),
            )?;
            self.ground_water_effects_stage_selected(
                assets,
                interpreter.as_deref_mut(),
                Some(id),
                Some(origin),
            )?;
            for (owner, context) in contexts {
                self.ground_wake(assets, interpreter.as_deref_mut(), owner, &context)?;
            }
            self.battle_ground_pulses_selected(
                assets,
                interpreter.as_deref_mut(),
                Some(id),
                Some(origin),
            )?;
        }
        Ok(())
    }

    pub(super) fn ground_effect_origin(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<GroundEffectOrigin> {
        // The matrix is rebuilt before its translation is copied; the
        // display-stage cache can still describe the preceding Run here.
        let root = self.position_character_matrix(
            assets,
            id,
            crate::commands::actor_semantics::NodeName::None,
            &mut Vec::new(),
        )?;
        Ok(GroundEffectOrigin {
            position: root.map_or(crate::placement::Vector3::ZERO, |root| {
                crate::placement::Vector3::new(root[0][3], root[1][3], root[2][3])
            }),
            posture: self
                .actors
                .get(id)
                .map_or_else(Default::default, |actor| actor.local_posture()),
        })
    }

    #[cfg(test)]
    pub(super) fn ground_effect_audio_stage(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        self.ground_effect_audio_stage_selected(assets, None, 1.0, None, None)
            .map(drop)
    }

    pub(super) fn ground_effect_audio_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        sync: f32,
        only: Option<ActorId>,
        origin: Option<GroundEffectOrigin>,
    ) -> io::Result<Vec<(ActorId, GroundContext)>> {
        if (!self.field_active && !self.battle.active())
            || self.map.slots.slots()[0].status == 0x2000
            || self.map.data_map().is_none()
            || matches!(self.background_mode_low6(), 3..=8)
        {
            return Ok(Vec::new());
        }

        self.collect_stage_actors(only);
        let ids = self.stage_ids.clone();
        let mut candidates = Vec::with_capacity(ids.len());
        for actor in ids {
            // A disabled ground effect returns before warm-up and foot
            // history, as does one with no collision.
            if self
                .actors
                .get(actor)
                .is_none_or(|actor| !actor.ground_effect_enabled || !actor.collision_present)
            {
                continue;
            }
            if let Some(actor) = self.actors.get_mut(actor)
                && actor.ground_effect_warmup != 0
            {
                actor.ground_effect_warmup -= 1;
                continue;
            }
            let Some((eligible, previous, sound, surface, gait, speed, height_window)) =
                self.actors.get(actor).map(|actor| {
                    let flags = actor
                        .clone_of
                        .and_then(|source| self.actors.get(source))
                        .and_then(|source| source.attributes)
                        .or(actor.attributes)
                        .map_or(0x40, |facts| facts.ground_sound_flags);
                    let delta = actor.animation.root_delta;
                    (
                        actor.data_attached
                            // A clone copies ordinary effect groups only; its
                            // separate ground-effect slot stays empty.
                            && actor.clone_of.is_none()
                            && actor.attributes.is_some_and(|facts| facts.ground_effect)
                            && (only.is_some() || actor.render.drawn(actor.data_attached))
                            && actor.floor.attribute & 2 != 0
                            && actor.floor_hit
                            && !jumping_or_falling(actor),
                        actor.ground_airborne_mask,
                        // This bit is tested for the sound only, after the
                        // landing's effects.
                        flags & 0x40 == 0,
                        (actor.floor.land_normal & 0x0f) as u8,
                        (flags >> 3) & 7,
                        // The pending differ is normalised by sync, then the
                        // sound/effect speed is limited to 15.
                        ((delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt()
                            / sync)
                            .min(15.0),
                        delta[1].max(10.0),
                    )
                })
            else {
                continue;
            };
            let context =
                self.ground_context(assets, actor, sync, surface, speed, sound, origin)?;
            // The foot nodes are read as view culling last made them, so a
            // pose switched this Run is seen on the next one.
            let feet = if eligible {
                self.actors
                    .get(actor)
                    .map_or([None; 4], |actor| actor.ground_feet_made)
            } else {
                [None; 4]
            };
            candidates.push(Candidate {
                actor,
                // Landscape follow (character flag bit 19) is tested. Losing
                // ground contact, or a jump/fall section, clears foot history,
                // so a new scene or a landing cannot emit old steps. The
                // landing and splash after the foot loop still run.
                previous: if eligible { previous } else { 0 },
                sound,
                surface,
                gait,
                speed,
                height_window,
                feet,
                context,
            });
        }

        let mut updates = Vec::with_capacity(candidates.len());
        let mut contexts = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let mut heights = [None; 4];
            for lane in 0..4 {
                let Some(foot) = candidate.feet[lane] else {
                    continue;
                };

                heights[lane] = assets.ground_effect_height(
                    self.map.data_map(),
                    foot,
                    candidate.height_window,
                )?;
            }
            let contacts = contact_transitions(candidate.previous, candidate.feet, heights);
            updates.push((candidate.actor, contacts.airborne));
            let id = footstep_id(candidate.surface, candidate.gait, candidate.speed);
            let context = candidate.context;
            let mut lanes = None;
            for (lane, name) in FOOT_NODES.iter().enumerate() {
                if contacts.landed & (1 << lane) == 0 {
                    continue;
                }
                if let (Some(foot), Some(height)) = (candidate.feet[lane], heights[lane]) {
                    // Effects stand at the ground height - 1 under the foot,
                    // or above a water surface.
                    let position = context.standing([foot[0], height - 1.0, foot[2]]);
                    if context.row.foot_effects() {
                        let lanes = match lanes {
                            Some(lanes) => lanes,
                            None => *lanes.insert(self.ground_foot_lanes(
                                assets,
                                candidate.actor,
                                &FOOT_NODES,
                            )?),
                        };
                        if let Some(lane) = lanes[lane] {
                            self.ground_step_effects(
                                assets,
                                interpreter.as_deref_mut(),
                                &context,
                                lane,
                                position,
                            )?;
                        }
                    }
                    self.ground_ripple(assets, interpreter.as_deref_mut(), &context, position)?;
                }
                let Some(id) = id.filter(|_| candidate.sound) else {
                    continue;
                };
                // The sound binds the actual foot hierarchy node, so offscreen
                // walking loops cannot become full-volume, centred SE.
                let spatial = self.bind_footstep_sound(
                    assets,
                    candidate.actor,
                    Some(*name),
                    lane as u8,
                    0x4000_0000,
                )?;
                self.push_audio_request(audio::AudioRequestKind::SePlay {
                    bank: 8,
                    id,
                    packed: 0x4000_0000,
                    positional: true,
                    in_world: false,
                    spatial,
                    params: audio::SeParams {
                        p5: 0,
                        p6: 0x20,
                        p7: 0x40,
                        p8: 0,
                    },
                });
            }
            self.ground_landing_effects(
                assets,
                interpreter.as_deref_mut(),
                candidate.actor,
                &context,
            )?;
            contexts.push((candidate.actor, context));
        }
        for (actor, airborne) in updates {
            if let Some(actor) = self.actors.get_mut(actor) {
                actor.ground_airborne_mask = airborne;
            }
        }
        Ok(contexts)
    }

    /// The root, differ and water height this Run reads, and the wake and wet
    /// countdowns, which run before the fall and contact
    /// gates.
    #[expect(
        clippy::too_many_arguments,
        reason = "Carries the values the native Run has already read."
    )]
    #[inline(never)]
    fn ground_context(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        surface: u8,
        speed: f32,
        sound: bool,
        origin: Option<GroundEffectOrigin>,
    ) -> io::Result<GroundContext> {
        let row = GroundType::of(surface);
        let origin = match origin {
            Some(origin) => origin,
            None => self.ground_effect_origin(assets, id)?,
        };
        let group = self.actors.get(id).map_or(0, |actor| actor.floor.group);
        let water = if row.water() {
            self.ground_water_height(assets, id, group)?
        } else {
            None
        };
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("ground effect actor disappeared"))?;
        let turning = actor.status_bit1;
        let mut wet = false;
        let mut body = [1.0; 4];
        if let Some(state) = actor.ground_water.as_mut() {
            if row.wake() {
                if state.wake > 0.0 {
                    state.wake -= sync;
                    state.wake -= speed;
                    if turning {
                        state.wake -= 2.0 * sync;
                    }
                }
            } else {
                state.wake = 0.0;
            }
            if row.water() {
                state.wet = 180.0;
            } else if state.wet > 0.0 {
                state.wet -= sync;
            }
            wet = state.wet > 0.0;
            body = state.scale;
        }
        let words = actor.floor.battle.payload;
        Ok(GroundContext {
            row,
            root: [origin.position.x, origin.position.y, origin.position.z],
            posture: origin.posture,
            delta_y: actor.animation.root_delta[1],
            speed,
            water,
            normal: [8, 9, 10].map(|word| f32::from_bits(words[word])),
            floor_height: actor.floor.last_height,
            body,
            walk: actor
                .collision_present
                .then_some(actor.camera_walk)
                .flatten()
                .map(crate::character_display::CharacterWalk::volume),
            sound,
            turning,
            landed: actor.fall.as_ref().is_some_and(|fall| fall.flags & 1 != 0),
            wet,
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/ground_effect_audio/tests.rs"]
mod tests;
