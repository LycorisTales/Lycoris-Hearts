use super::{EventAssets, World};
use crate::particles::{Matrix, parameters::EmitterParameters};
use std::io;

/// Loader-owned immutable SAF and tree decode, shared by checkpoints.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PreparedAnimation {
    pub bytes: Vec<u8>,
    pub parsed: lycoris_formats::fas::OwnedAnimation,
    pub nodes: Vec<PreparedNode>,
    pub order: Vec<usize>,
    pub bindings: Vec<Option<usize>>,
    pub authored_scale: bool,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PreparedNode {
    pub local: lycoris_formats::ssf::TransformChannels,
    pub pivot: lycoris_formats::ssf::TransformChannels,
    pub parent: Option<usize>,
    pub flags: u16,
    pub root: bool,
    pub composes: bool,
}

/// Object fields for static camera-facing emitters. This is source hierarchy
/// metadata, independent of whether the map owns a SAF controller.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PreparedCameraHierarchy {
    pub nodes: Vec<PreparedNode>,
    pub order: Vec<usize>,
    pub authored_scale: Vec<bool>,
}

impl PreparedCameraHierarchy {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.nodes.capacity() * std::mem::size_of::<PreparedNode>()
            + self.order.capacity() * std::mem::size_of::<usize>()
            + self.authored_scale.capacity()
    }
}

impl PreparedAnimation {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.bytes.capacity()
            + self.parsed.retained_bytes()
            + self.nodes.capacity() * std::mem::size_of::<PreparedNode>()
            + self.order.capacity() * std::mem::size_of::<usize>()
            + self.bindings.capacity() * std::mem::size_of::<Option<usize>>()
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleFrame {
    pub slot: usize,
    pub emitter: Matrix,
    pub engine: Option<Matrix>,
    /// This Run's world matrix of the slot's volume-11 polygon object.
    pub mesh: Option<Matrix>,
    /// This Run's world matrix of the engine's tree parent, for an engine whose
    /// facing gate reads it (`parameters::ClipOut::parent_world`).
    #[serde(default)]
    pub parent: Option<Matrix>,
    pub writes: Vec<ParticleWrite>,
    #[serde(default)]
    pub deflectors: Vec<Matrix>,
}

impl ParticleFrame {
    fn apply_deflectors(&self, particles: &mut crate::particles::ParticleWorld, emitter: usize) {
        if !self.deflectors.is_empty()
            && let Some(owner) = particles.emitters.get_mut(emitter)
        {
            for (deflector, &world) in owner.parameters.deflectors.iter_mut().zip(&self.deflectors)
            {
                deflector.world = world;
            }
            let start = owner.parameters.deflectors.len();
            let mut ancillary = self.deflectors.iter().skip(start);
            for (wave, &world) in owner
                .parameters
                .deflectors
                .iter_mut()
                .filter_map(|d| d.wave.as_mut())
                .zip(&mut ancillary)
            {
                wave.world = world;
            }
            for (wind, &world) in owner.parameters.winds.iter_mut().zip(ancillary) {
                wind.world = world;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ParticleWrite {
    Scalar { id: i16, value: f32 },
    Vector { id: i16, value: [f32; 3] },
}

impl ParticleWrite {
    pub fn apply(self, p: &mut EmitterParameters) -> bool {
        match self {
            Self::Scalar { id, value } => match id {
                98 => p.falloff = value,
                115 | 116 => {
                    p.launch_base[0] = value;
                    p.launch_scalars[0] = value;
                }
                117 | 118 => {
                    p.launch_range[0] = value;
                    p.launch_scalars[1] = value;
                }
                265 => p.record[0] = (value + 0.5) as i32 as u8,
                267 => p.record[1] = (value + 0.5) as i32 as u8,
                91 | 92 => p.rate = value,
                93 | 94 => p.rate_percent = value,
                155 | 156 => p.colour[3] = value,
                159 | 160 => p.colour_range[3] = value,
                161 | 162 => p.rotation[0] = value,
                163 | 164 => p.rotation[1] = value,
                165 | 166 => p.rotation_speed[0] = value,
                167 | 168 => p.rotation_speed[1] = value,
                169 | 170 => p.scale[0] = value,
                171 | 172 => p.scale[1] = value,
                173 | 174 => p.scale_speed[0] = value,
                175 | 176 => p.scale_speed[1] = value,
                179 | 180 => p.colour_speed[3] = value,
                183 | 184 => p.colour_speed_range[3] = value,
                187 | 188 => p.colour_accel[3] = value,
                _ => return false,
            },
            Self::Vector { id: 95 | 96, value } => {
                p.extent[..3].copy_from_slice(&value);
            }
            Self::Vector {
                id: 111 | 112,
                value,
            } => {
                if p.launch == crate::particles::parameters::Launch::PositionBasedXz {
                    p.launch_base[1] = value[1];
                } else {
                    p.launch_base[..3].copy_from_slice(&value);

                    p.launch_scalars[0] = value[0];
                    p.launch_scalars[2] = value[2];
                }
            }
            Self::Vector {
                id: 113 | 114,
                value,
            } => {
                if p.launch == crate::particles::parameters::Launch::PositionBasedXz {
                    p.launch_range[1] = value[1];
                } else {
                    p.launch_range[..3].copy_from_slice(&value);
                    p.launch_scalars[1] = value[0]; // the initial all-direction value
                }
            }
            Self::Vector { id: 136, value } => {
                p.accel_base[..3].copy_from_slice(&value);
            }
            Self::Vector {
                id: 181 | 182,
                value,
            } => {
                p.colour_speed_range[..3].copy_from_slice(&value);
            }
            Self::Vector {
                id: 185 | 186,
                value,
            } => {
                p.colour_accel[..3].copy_from_slice(&value);
            }
            Self::Vector {
                id: 177 | 178,
                value,
            } => {
                p.colour_speed[..3].copy_from_slice(&value);
            }
            Self::Vector {
                id: 153 | 154,
                value,
            } => {
                p.colour[..3].copy_from_slice(&value);
            }
            Self::Vector {
                id: 157 | 158,
                value,
            } => {
                p.colour_range[..3].copy_from_slice(&value);
                p.colour_range[3] = p.colour[3];
            }
            _ => return false,
        }
        true
    }

    /// Value type 90 follows the emitter to the attached engine, then to its
    /// pool. A missing target makes the store a no-op. Together emitters share
    /// their partner's engine, so the store targets that pool.
    pub fn apply_to(self, particles: &mut crate::particles::ParticleWorld, emitter: usize) -> bool {
        if let Self::Scalar { id: 90, value } = self {
            let Some(engine) = particles
                .emitters
                .get(emitter)
                .and_then(|entry| particles.engines.get_mut(entry.engine))
            else {
                return false;
            };
            engine.life_param = value;
            return true;
        }
        particles
            .emitters
            .get_mut(emitter)
            .is_some_and(|entry| self.apply(&mut entry.parameters))
    }
}

impl World {
    pub(super) fn map_particle_frames(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        self.staged_particle_frames(assets)?;
        let gate = self.policy.map_particle_visibility;
        let tree = match self.map_particle_owner.as_ref() {
            Some(owner) if gate => self.map_particle_tree(assets, &owner.pack)?,
            _ => None,
        };
        let Some(owner) = self.map_particle_owner.as_mut() else {
            return Ok(());
        };

        let camera = self
            .camera_system
            .frame
            .map(|frame| crate::particles::frame::CameraFrame::from_world(&frame.world));
        let active: Vec<_> = owner
            .emitters
            .iter()
            .map(|&emitter| {
                self.particles.emitters.get(emitter).is_some_and(|entry| {
                    entry.alive && self.particles.engines.get(entry.engine).is_some()
                })
            })
            .collect();
        // Emitters start at attachment. Apply animation values only once
        // the map has finished setup.
        let settled = self.map.animation.settled && self.map.displayed == Some(owner.pack.map);
        let (frame, day, objects, root) = if settled {
            (
                self.map.animation.evaluated_frame(),
                Some(self.map.background_phase()?),
                self.map.object_animation.frames.as_slice(),
                self.map.root_position_before_animation(),
            )
        } else {
            (None, None, &[][..], None)
        };
        let frames = assets.sample_map_particles_with_camera(
            &owner.pack,
            frame,
            day,
            objects,
            &mut owner.locals,
            &mut owner.euler,
            root,
            camera,
            &active,
        )?;
        for frame in frames {
            let Some(emitter) = owner.emitters.get(frame.slot).copied() else {
                return Err(io::Error::other(
                    "map particle values name a slot outside the tree",
                ));
            };

            self.particles
                .set_live_frame(emitter, frame.emitter, frame.engine);
            frame.apply_deflectors(&mut self.particles, emitter);
            if let Some(mesh) = frame.mesh {
                self.particles.set_mesh_frame(emitter, mesh);
            }
            if let Some(parent) = frame.parent {
                self.particles.set_parent_frame(emitter, parent);
            }
            for write in frame.writes {
                if write.apply_to(&mut self.particles, emitter)
                    && matches!(write, ParticleWrite::Scalar { id: 91..=94, .. })
                {
                    self.subsystems.particle_rate_writes =
                        self.subsystems.particle_rate_writes.saturating_add(1);
                }
            }
        }

        let tree = tree
            .as_ref()
            .map(|(map, tree, inputs)| (&**tree, inputs, &self.map.object_visibility, *map));
        for (slot, &emitter) in owner.emitters.iter().enumerate() {
            let flags = if gate {
                visibility_flags(&owner.pack, &self.map.visibility, tree, slot)?
            } else {
                0
            };
            self.particles.set_engine_visibility(emitter, flags);
        }
        owner.hidden.clear();
        for &emitter in &owner.emitters {
            owner.hidden.push(
                self.particles
                    .emitters
                    .get(emitter)
                    .and_then(|entry| self.particles.engines.get(entry.engine))
                    .is_some_and(|engine| engine.draw_flags & 0x41 != 0),
            );
        }
        Ok(())
    }
}

impl World {
    /// Staged trees run with their tree attachment matrices: the map SAF clock,
    /// object frames and Root placement this session carries belong to the
    /// displayed slot. The no-render flag hides every engine. The background
    /// process runs values only on the displayed slot's controller, so a staged
    /// tree has no SAF clock at all, not even the WLD_ day walk; only the
    /// engines' own camera posture Run applies.
    fn staged_particle_frames(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let camera = self
            .camera_system
            .frame
            .map(|frame| crate::particles::frame::CameraFrame::from_world(&frame.world));
        for index in 0..self.staged_particle_owners.len() {
            let active: Vec<_> = self.staged_particle_owners[index]
                .1
                .emitters
                .iter()
                .map(|&emitter| {
                    self.particles.emitters.get(emitter).is_some_and(|entry| {
                        entry.alive && self.particles.engines.get(entry.engine).is_some()
                    })
                })
                .collect();
            let owner = &mut self.staged_particle_owners[index].1;
            let frames = assets.sample_map_particles_with_camera(
                &owner.pack,
                None,
                None,
                &[],
                &mut owner.locals,
                &mut owner.euler,
                None,
                camera,
                &active,
            )?;
            for frame in frames {
                let Some(emitter) = owner.emitters.get(frame.slot).copied() else {
                    return Err(io::Error::other(
                        "staged particle values name a slot outside the tree",
                    ));
                };
                self.particles
                    .set_live_frame(emitter, frame.emitter, frame.engine);
                frame.apply_deflectors(&mut self.particles, emitter);
                if let Some(mesh) = frame.mesh {
                    self.particles.set_mesh_frame(emitter, mesh);
                }
                if let Some(parent) = frame.parent {
                    self.particles.set_parent_frame(emitter, parent);
                }
                for write in frame.writes {
                    write.apply_to(&mut self.particles, emitter);
                }
            }
            owner.hidden.clear();
            for &emitter in &owner.emitters {
                self.particles.set_engine_visibility(emitter, 1);
                owner.hidden.push(true);
            }
        }
        Ok(())
    }
}

impl World {
    /// Slot 0's tree when it holds the pack's map, with the animation inputs
    /// only when an emitter's engine is gated.
    fn map_particle_tree(
        &self,
        assets: &mut dyn EventAssets,
        pack: &super::MapParticlePack,
    ) -> io::Result<
        Option<(
            u32,
            std::sync::Arc<crate::background::VisibilityTree>,
            crate::background::VisibilityInputs,
        )>,
    > {
        let Some((map, tree)) = self.slot0_tree_for_reading(assets)? else {
            return Ok(None);
        };
        if map != pack.map {
            return Ok(None);
        }
        let gated = pack.tree.iter().any(|entry| {
            tree.objects()
                .get(entry.node_index)
                .and_then(|object| object.emitter)
                .and_then(|emitter| emitter.engine)
                .is_some_and(|engine| engine.gated)
        });
        let inputs = if gated && self.map.animation.settled && self.map.displayed == Some(map) {
            self.visibility_inputs(assets, map)?
        } else {
            crate::background::VisibilityInputs::default()
        };
        Ok(Some((map, tree, inputs)))
    }
}

/// The engine's bit 0 from the slot's no-render flag and its bit 0x40 from
/// slot 0's tree; an entry outside the tree takes no 0x40.
fn visibility_flags(
    pack: &super::MapParticlePack,
    visibility: &crate::background::BackgroundVisibility,
    tree: Option<(
        &crate::background::VisibilityTree,
        &crate::background::VisibilityInputs,
        &crate::background::ObjectVisibility,
        u32,
    )>,
    slot: usize,
) -> io::Result<u16> {
    let no_render = u16::from(visibility.display(0) == Some(false));
    let (Some(entry), Some((tree, inputs, state, map))) = (pack.tree.get(slot), tree) else {
        return Ok(no_render);
    };
    let Some(engine) = u32::try_from(entry.node_index)
        .ok()
        .and_then(|node| tree.engine_node(node))
    else {
        return Ok(no_render);
    };
    let hidden = tree.hidden_40(engine, true, inputs, state, map)?;
    Ok(no_render | if hidden { 0x40 } else { 0 })
}

#[cfg(test)]
#[path = "../../tests/unit/world/map_particles/tests.rs"]
mod tests;
