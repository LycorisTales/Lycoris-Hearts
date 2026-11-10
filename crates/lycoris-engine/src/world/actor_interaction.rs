use super::{EventAssets, PendingScriptStart, World};
use crate::{
    actors::ActorId,
    fall_control::ee,
    pad::{CIRCLE, Ps2PadState},
};
use std::io;

const TALK_MODE: u8 = 0x0d;
const TALK_MEMBER: u8 = 4;
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct TalkCandidate {
    character: u16,
    variant: u16,
    action: u16,
    distance: f32,
}

impl World {
    pub(crate) fn run_actor_interaction(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        pad: Ps2PadState,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        if !pad.connected {
            return Ok(false);
        }
        let talk_disabled = self.session_seed.as_ref().is_some_and(|seed| {
            seed.state
                .flags
                .get(crate::world::pad::BUTTON_CONFIG_FLAG_A)
        });
        // CharacterControlByJoyPad 3888D0..3889B0: circle new-press, config
        // flag 891 clear, IsWorkingFade(0) == 0 (slot 0 only, the colour
        // fade: SetColorFade 2B1684) and CGame+0x28 == 0.
        let fade_running = self
            .fade
            .get(0)
            .is_some_and(|effect| crate::fade::FadeEffect::working(effect) != 0);
        if !talk_disabled
            && !fade_running
            && self.application.field_game.talk_wait == 0.0
            && pad.pressed & CIRCLE != 0
            && self.start_talk_interaction(assets, hero, interpreter.as_deref_mut())?
        {
            if let Some(interpreter) = interpreter {
                self.dispatch_pending_script_starts(assets, interpreter)?;
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// CGame::CheckAround 387680..387E88.
    fn start_talk_interaction(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        let Some(hero_actor) = self.actors.get(hero) else {
            return Ok(false);
        };
        let hero_position = hero_actor.placement.position.as_array();
        // 3876DC..3876FC: sub.s 3pi/2 - the hero's rotate Y.
        let hero_heading = ee::sub(
            f32::from_bits(0x4096_cbe4),
            hero_actor.placement.posture.yaw,
        );
        // 387750..3877F4: the controlled hero's person allowance 3 ends the
        // check (an absent record reads as 0 here).
        if self.person_allowance(hero_actor.number) == 3 {
            return Ok(false);
        }
        let mut candidates = Vec::new();

        // 387810..387CF4: slots in ascending order.
        for actor in self.actors.iter() {
            if actor.id == hero
                || actor.clone_of.is_some()
                || !actor.render.drawn(actor.data_attached)
            {
                continue;
            }
            let (Some(bounds), Some(action)) = (actor.interaction_bounds, actor.action) else {
                continue;
            };
            let position = actor.placement.position.as_array();
            // 387958..387A0C: a non-zero offset is turned by fast_sincosf
            // 1E8E60 of the actor's yaw (mula.s/madd.s) and add.s to the root.
            let target = if bounds.offset_x != 0.0 || bounds.offset_z != 0.0 {
                let [cosine, sine] =
                    crate::particles::math::fast_sincos(actor.placement.posture.yaw);
                let x = ee::add(
                    ee::mul(bounds.offset_x, cosine),
                    ee::mul(bounds.offset_z, sine),
                );
                let z = ee::add(
                    ee::mul(bounds.offset_x, ee::neg(sine)),
                    ee::mul(bounds.offset_z, cosine),
                );
                [
                    ee::add(position[0], x),
                    ee::add(position[1], 0.0),
                    ee::add(position[2], z),
                ]
            } else {
                position
            };
            // 387A10..387A9C: hero minus target, sqrt.s of (dx*dx) + (dz*dz);
            // `c.le.s` radius, then the root's dy against min (`c.lt.s`) and
            // max (`c.le.s`).
            let distance = planar_distance(hero_position, target);
            let dy = ee::sub(hero_position[1], position[1]);
            if !ee::le(distance, bounds.radius)
                || ee::lt(dy, bounds.min_y)
                || !ee::le(dy, bounds.max_y)
            {
                continue;
            }
            // 387AA4..387AFC: the root distance picks the facing limit.
            let facing_limit = if ee::lt(planar_distance(hero_position, position), 150.0) {
                f32::from_bits(0x3f49_0fdb)
            } else {
                f32::from_bits(0x3f1c_61aa)
            };
            // 387B00..387C18: atan2f of (hero - root) z over x, both angles
            // fmodf-wrapped, the folded arc against the limit.
            let toward = super::fall_ground::atan2f(
                ee::sub(hero_position[2], position[2]),
                ee::sub(hero_position[0], position[0]),
            );
            if !ee::le(folded_arc(hero_heading, toward), facing_limit) {
                continue;
            }
            // 387C20..387CCC: a person number below 0x132 with allowance 3
            // cannot be the winner.
            if actor.number < 0x132 && self.person_allowance(actor.number) == 3 {
                continue;
            }
            candidates.push(TalkCandidate {
                character: actor.number as u16,
                variant: actor.packed as u16,
                action,
                distance,
            });
        }

        // 387A60 and 387CD4..387CE0: one winner, kept only on a strict
        // `distance < best` from 0x7F7FFFFF in slot order; it must carry
        // talk member 4 (_get_act_data 283360 at 3878D0).
        let mut best = f32::MAX;
        let mut winner = None;
        for candidate in candidates {
            if !ee::lt(candidate.distance, best) {
                continue;
            }
            if self
                .action_script_for_selection(
                    assets,
                    candidate.character,
                    candidate.variant,
                    candidate.action,
                    TALK_MEMBER,
                    None,
                )?
                .is_none()
            {
                continue;
            }
            best = candidate.distance;
            winner = Some(candidate);
        }
        // 387CFC..387DCC: only the winner is tried.
        if let Some(candidate) = winner {
            if candidate.character < 0x131 && candidate.variant == 0 {
                return self.request_person_reaction(
                    assets,
                    candidate.character,
                    TALK_MODE,
                    interpreter.as_deref_mut(),
                );
            }
            // 387D98: the script path only for numbers below 0x8CB.
            if candidate.character >= 0x8cb {
                return Ok(false);
            }
            // The winner scan above already found its talk member.
            {
                if let Some(interpreter) = interpreter.as_deref_mut() {
                    self.capture_reaction_battle_flags(
                        candidate.character,
                        candidate.variant,
                        &interpreter.flags,
                    );
                    let result = interpreter.set_script_number(
                        &mut super::WorldHost {
                            world: self,
                            assets,
                        },
                        TALK_MODE,
                        0,
                        candidate.character,
                        candidate.variant,
                        0.0,
                    )?;

                    return Ok(!result.failed);
                }
                self.pending_script_starts.push(PendingScriptStart {
                    mode: TALK_MODE,
                    script: 0,
                    character: candidate.character,
                    variant: candidate.variant,
                });
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl World {
    /// CheckAround 3877B8..3877E8 / 387C98..387CC8: max(+0x330 & 3,
    /// (+0x330 >> 2) & 3) of the person record; numbers past 0x130 have none.
    fn person_allowance(&self, number: u32) -> u8 {
        if number >= 0x131 {
            return 0;
        }
        self.persons.get(number as u16).map_or(0, |person| {
            let flags = person.flags[0];
            (flags & 3).max((flags >> 2) & 3)
        })
    }
}

/// sub.s hero - point on X and Z, sqrt.s of (dx*dx) + (dz*dz).
fn planar_distance(hero: [f32; 3], point: [f32; 3]) -> f32 {
    let dx = ee::sub(hero[0], point[0]);
    let dz = ee::sub(hero[2], point[2]);
    ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz)))
}

/// CheckAround 387B2C..387C10: both angles fmodf 1216A8-wrapped into
/// [0, 2pi), the sub.s arc, folded past pi, as a magnitude.
fn folded_arc(heading: f32, toward: f32) -> f32 {
    const PI: f32 = f32::from_bits(0x4049_0fdb);
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    let wrap = |angle: f32| {
        let angle = super::fall_ground::fmodf(angle, TAU);
        if ee::lt(angle, 0.0) {
            ee::add(angle, TAU)
        } else {
            angle
        }
    };
    let (heading, toward) = (wrap(heading), wrap(toward));
    let mut arc = ee::sub(toward, heading);
    if ee::lt(arc, 0.0) {
        arc = ee::sub(heading, toward);
    }
    if ee::lt(PI, arc) {
        arc = ee::sub(TAU, arc);
    }
    arc
}

#[cfg(test)]
#[path = "../../tests/unit/world/actor_interaction/tests.rs"]
mod tests;
