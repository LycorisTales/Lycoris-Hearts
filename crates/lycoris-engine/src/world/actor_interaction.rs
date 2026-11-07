use super::{EventAssets, PendingScriptStart, World};
use crate::{
    actors::ActorId,
    movement::{look_at, sin_cos},
    pad::{CIRCLE, Ps2PadState},
};
use std::{cmp::Ordering, io};

const TALK_MODE: u8 = 0x0d;
const TALK_MEMBER: u8 = 4;
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct TalkCandidate {
    id: ActorId,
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
        let fade_running = self
            .dissolve
            .as_ref()
            .is_some_and(|effect| effect.working() != 0)
            || (0..3).any(|slot| {
                self.fade
                    .get(slot)
                    .is_some_and(|effect| crate::fade::FadeEffect::working(effect) != 0)
            });
        if !talk_disabled
            && !fade_running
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
        let hero_yaw = hero_actor.placement.posture.yaw;
        let mut candidates = Vec::new();

        for actor in self.actors.iter() {
            if actor.id == hero
                || actor.clone_of.is_some()
                || !actor.render.drawn(actor.data_attached)
            {
                continue;
            }
            let character = actor.number as u16;
            let variant = actor.packed as u16;
            if !uses_direct_action_dispatch(character, variant)
                && !(character > 0 && character < 0x131 && variant == 0)
            {
                continue;
            }
            let (Some(bounds), Some(action)) = (actor.interaction_bounds, actor.action) else {
                continue;
            };
            let position = actor.placement.position.as_array();
            let (sine, cosine) = sin_cos(actor.placement.posture.yaw);
            let target = [
                position[0] + bounds.offset_x * cosine + bounds.offset_z * sine,
                position[1],
                position[2] + bounds.offset_z * cosine - bounds.offset_x * sine,
            ];
            let dx = target[0] - hero_position[0];
            let dz = target[2] - hero_position[2];
            let distance = dx.hypot(dz);
            let dy = hero_position[1] - target[1];
            if distance > bounds.radius || dy < bounds.min_y || dy > bounds.max_y {
                continue;
            }

            let root_distance =
                (position[0] - hero_position[0]).hypot(position[2] - hero_position[2]);
            let target_yaw = look_at(hero_position, position).1;
            let facing_error = angle_distance(hero_yaw, target_yaw);

            let facing_limit = if root_distance < 150.0 {
                f32::from_bits(0x3f49_0fdb)
            } else {
                f32::from_bits(0x3f1c_61aa)
            };
            if facing_error > facing_limit {
                continue;
            }
            candidates.push(TalkCandidate {
                id: actor.id,
                character,
                variant,
                action,
                distance,
            });
        }

        candidates.sort_by(|left, right| {
            left.distance
                .partial_cmp(&right.distance)
                .unwrap_or(Ordering::Equal)
                .then_with(|| left.id.index.cmp(&right.id.index))
        });
        for candidate in candidates {
            if candidate.character < 0x131 && candidate.variant == 0 {
                if self.request_person_reaction(
                    assets,
                    candidate.character,
                    TALK_MODE,
                    interpreter.as_deref_mut(),
                )? {
                    return Ok(true);
                }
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
                .is_some()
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

/// Person id/variant zero goes through the person manager reaction gates.
/// Other live entities use their loaded action's talk member. USA CheckAround
/// (0x3878c4) asks for member 4 without an entity-number upper bound.
fn uses_direct_action_dispatch(character: u16, variant: u16) -> bool {
    character >= 0x0131 || variant != 0
}

fn angle_distance(left: f32, right: f32) -> f32 {
    let pi = std::f32::consts::PI;
    ((left - right + pi).rem_euclid(2.0 * pi) - pi).abs()
}

#[cfg(test)]
#[path = "../../tests/unit/world/actor_interaction/tests.rs"]
mod tests;
