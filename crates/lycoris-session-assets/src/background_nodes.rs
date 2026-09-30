use crate::map_particles;
use lycoris_assets::{lights, transform};
use lycoris_engine::world::{
    BackgroundPoseState, map_object_animation::Frame, map_particles::PreparedAnimation,
};
use lycoris_formats::{chain, ssf};
use std::{io, sync::Arc};

#[derive(Debug)]
pub(crate) struct Nodes {
    names: Vec<Vec<u8>>,
    matrices: Vec<Option<transform::NodeMatrices>>,
    animation: Option<Arc<PreparedAnimation>>,
}
impl Nodes {
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.names.capacity() * std::mem::size_of::<Vec<u8>>()
            + self.names.iter().map(Vec::capacity).sum::<usize>()
            + self.matrices.capacity() * std::mem::size_of::<Option<transform::NodeMatrices>>()
            + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
    }
    pub(crate) fn contains(&self, name: &[u8; 16]) -> bool {
        self.names.iter().any(|stored| {
            for (i, requested) in name.iter().enumerate() {
                if stored.get(i).copied().unwrap_or(0) != *requested {
                    return false;
                }
                if *requested == 0 {
                    return true;
                }
            }
            true
        })
    }

    pub(crate) fn prepare(scene: &[u8], saf: Option<&[u8]>) -> io::Result<Option<Self>> {
        let segments = chain::segments(scene, super::SEGMENT_LIMIT)?;
        let Some(segment) = segments.iter().find(|s| s.magic == *b"FSS\0") else {
            return Ok(None);
        };
        let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
        let matrices = lights::evaluate_tree(
            &tree,
            &segments,
            transform::translated_root([0.0; 3])?,
            transform::ScaleFlagMode::Authored,
            super::NODE_LIMIT,
        )?;
        Ok(Some(Self {
            names: tree
                .nodes
                .iter()
                .map(|n| n.name.unwrap_or_default().to_vec())
                .collect(),
            matrices,
            animation: saf
                .map(|b| map_particles::prepare_animation_bytes(scene, b.to_vec()))
                .transpose()?
                .flatten(),
        }))
    }
    pub(crate) fn sample(
        &self,
        sampler: &mut Option<map_particles::Sampler>,
        map: u32,
        name: &[u8; 16],
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        state: &mut BackgroundPoseState,
    ) -> io::Result<Option<lycoris_engine::dynamics::Matrix>> {
        let Some(index) = self.names.iter().position(|n| {
            for i in 0..16 {
                if n.get(i).copied().unwrap_or(0) != name[i] {
                    return false;
                }
                if name[i] == 0 {
                    return true;
                }
            }
            true
        }) else {
            return Ok(None);
        };
        if state.map != Some(map) {
            *state = BackgroundPoseState {
                map: Some(map),
                ..Default::default()
            };
        }
        let matrices = if let Some(animation) = &self.animation {
            &map_particles::sample_pose(
                sampler,
                animation,
                frame,
                day,
                objects,
                &mut state.locals,
                &mut state.euler,
            )?
            .matrices
        } else {
            &self.matrices
        };
        Ok(matrices
            .get(index)
            .and_then(|m| m.as_ref())
            .map(|m| m.world))
    }
}
