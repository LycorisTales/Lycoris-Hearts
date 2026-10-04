//! The camera-posture part of native CParticleEmitter::Run1FED00.
use super::*;

pub(super) fn camera_sources(
    pack: &MapParticlePack,
    names: &[[u8; crate::animation_driver::TRACK_NAME_BYTES]],
    channels: &[crate::dynamics::NodeChannels],
    parents: &[Option<u32>],
) -> io::Result<Vec<crate::node_billboard::BillboardSource>> {
    pack.tree
        .iter()
        .filter(|entry| entry.camera_frame_flags & 0x380 != 0)
        .map(|entry| {
            let node = entry.node_index;
            let name = names.get(node).copied().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "particle camera node has no prepared FSS name",
                )
            })?;
            let authored = channels.get(node).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "particle camera node has no prepared FSS local",
                )
            })?;
            let compensation_parent = parents.get(node).copied().flatten().and_then(|parent| {
                let index = usize::try_from(parent).ok()?;
                let _grandparent = parents.get(index).copied().flatten()?;
                Some((parent, *names.get(index)?))
            });
            Ok(crate::node_billboard::BillboardSource {
                node: u32::try_from(node).map_err(io::Error::other)?,
                name,
                attributes: u32::from(entry.camera_frame_flags & 0x380) >> 3,
                authored_rotation: authored.rotation,
                compensation_parent,
            })
        })
        .collect()
}

impl World {
    pub(super) fn defer_particle_node_billboards(&mut self, id: ActorId) {
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };
        let Some(colours) = actor.animation.colours.as_ref() else {
            return;
        };
        actor
            .billboards
            .defer_particle_nodes(colours.layout.nodes.iter().enumerate().filter_map(
                |(node, entry)| {
                    (entry.source_node_type == 10)
                        .then(|| u32::try_from(node).ok())
                        .flatten()
                },
            ));
    }

    pub(super) fn run_actor_particle_camera_frames(&mut self) -> io::Result<()> {
        // Both native camera branches skip a null gpCameraManager+94. A
        // halted Particle task never reaches this method; emitter emission
        // rate, visibility and zero elapsed time do not suppress the writer.
        let Some(world) = self.camera_system.frame.map(|frame| frame.world) else {
            return Ok(());
        };
        let camera = crate::particles::frame::CameraFrame::from_world(&world);
        for owner in &self.actor_particle_owners {
            let Some(pack) = owner.pack.as_ref() else {
                continue;
            };
            let Some(actor) = self.actors.get_mut(owner.actor) else {
                continue;
            };
            actor.billboards.run_particles(
                camera,
                &actor.animation.pose,
                &mut actor.overrides,
                |node| {
                    pack.tree
                        .iter()
                        .zip(&owner.emitters)
                        .any(|(source, &emitter)| {
                            source.node_index == node as usize
                                && self.particles.emitters.get(emitter).is_some_and(|entry| {
                                    entry.alive
                                        && self.particles.engines.get(entry.engine).is_some()
                                })
                        })
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/particle_frames.rs"]
mod tests;
