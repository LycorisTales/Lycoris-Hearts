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

#[derive(Debug, Clone, Copy)]
struct Candidate {
    actor: ActorId,
    previous: u8,
    surface: u8,
    gait: u8,
    speed: f32,
    height_window: f32,
    feet: [Option<[f32; 3]>; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub(super) fn ground_effect_audio_stage(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if !self.field_active
            || self.map.data_map().is_none()
            || matches!(self.background_mode_low6(), Some(3..=8))
        {
            return Ok(());
        }

        self.collect_unhalted_slot_order();
        let ids = self.stage_ids.clone();
        let mut candidates = Vec::with_capacity(ids.len());
        for actor in ids {
            if let Some(actor) = self.actors.get_mut(actor)
                && actor.ground_effect_warmup != 0
            {
                actor.ground_effect_warmup -= 1;
                continue;
            }
            let Some((eligible, previous, surface, gait, speed, height_window)) =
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
                            // CharacterClone copies ordinary effect groups only;
                            // its separate +330 ground-effect slot stays empty
                            // (USA293D60..293EE4).
                            && actor.clone_of.is_none()
                            && actor.attributes.is_some_and(|facts| facts.ground_effect)
                            && actor.render.drawn(actor.data_attached)
                            && actor.floor.attribute & 2 != 0
                            && actor.floor_hit
                            && flags & 0x40 == 0,
                        actor.ground_airborne_mask,
                        (actor.floor.land_normal & 0x0f) as u8,
                        (flags >> 3) & 7,
                        (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt(),
                        delta[1].max(10.0),
                    )
                })
            else {
                continue;
            };
            if !eligible {
                // USA294910 tests ch+08 bit19. Losing ground contact clears
                // foot history (294FD0), so a new scene cannot emit old steps.
                if let Some(actor) = self.actors.get_mut(actor) {
                    actor.ground_airborne_mask = 0;
                }
                continue;
            }
            let mut feet = [None; 4];
            for (lane, name) in FOOT_NODES.iter().enumerate() {
                feet[lane] = self
                    .actor_node_matrix(assets, actor, name)?
                    .map(|matrix| [matrix[0][3], matrix[1][3], matrix[2][3]]);
            }
            candidates.push(Candidate {
                actor,
                previous,
                surface,
                gait,
                speed,

                height_window,
                feet,
            });
        }

        let mut updates = Vec::with_capacity(candidates.len());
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
            let Some(id) = footstep_id(candidate.surface, candidate.gait, candidate.speed) else {
                continue;
            };
            for (lane, name) in FOOT_NODES.iter().enumerate() {
                if contacts.landed & (1 << lane) == 0 {
                    continue;
                }
                // USA294F70 binds the actual foot hierarchy node, so offscreen
                // walking loops cannot become full-volume, centred SE.
                let spatial = self.bind_footstep_sound(
                    assets,
                    candidate.actor,
                    *name,
                    lane as u8,
                    0x4000_0000,
                )?;
                self.push_audio_request(audio::AudioRequestKind::SePlay {
                    bank: 8,
                    id,
                    packed: 0x4000_0000,
                    positional: true,
                    spatial,
                    params: audio::SeParams {
                        p5: 0,
                        p6: 0x20,
                        p7: 0x40,
                        p8: 0,
                    },
                });
            }
        }
        for (actor, airborne) in updates {
            if let Some(actor) = self.actors.get_mut(actor) {
                actor.ground_airborne_mask = airborne;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/ground_effect_audio/tests.rs"]
mod tests;
