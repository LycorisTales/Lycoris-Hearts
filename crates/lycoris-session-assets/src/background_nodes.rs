use crate::map_particles;
use lycoris_assets::{lights, transform};
use lycoris_engine::world::{
    BackgroundPoseState, background_vibration::RootPositionTarget, map_object_animation::Frame,
    map_particles::PreparedAnimation,
};
use lycoris_formats::{chain, ssf};
use std::{io, sync::Arc};

#[derive(Debug)]
pub(crate) struct Nodes {
    names: Vec<Vec<u8>>,
    matrices: Vec<Option<transform::NodeMatrices>>,
    animation: Option<Arc<PreparedAnimation>>,
    root: Option<usize>,
    root_is_runtime: bool,
    under_root: Vec<bool>,
}

#[cfg(test)]
#[path = "../tests/unit/background_nodes/vibration_tests.rs"]
mod vibration_tests;
impl Nodes {
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.names.capacity() * std::mem::size_of::<Vec<u8>>()
            + self.names.iter().map(Vec::capacity).sum::<usize>()
            + self.matrices.capacity() * std::mem::size_of::<Option<transform::NodeMatrices>>()
            + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
            + self.under_root.capacity() * std::mem::size_of::<bool>()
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

    pub(crate) fn root_position_target(&self) -> io::Result<RootPositionTarget> {
        match self.root {
            None => Ok(RootPositionTarget::Missing),
            Some(node) if self.root_is_runtime => Ok(RootPositionTarget::Node(node)),
            Some(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "background named Root is not the qualified replacement hierarchy root",
            )),
        }
    }

    pub(crate) fn prepare(scene: &[u8], saf: Option<&[u8]>) -> io::Result<Option<Self>> {
        let segments = chain::segments(scene, super::SEGMENT_LIMIT)?;
        let Some(segment) = segments.iter().find(|s| s.magic == *b"FSS\0") else {
            return Ok(None);
        };
        let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
        let root = tree.nodes.iter().position(|node| {
            node.name.is_some_and(|name| {
                name.split(|byte| *byte == 0).next() == Some(b"Root".as_slice())
            })
        });
        let hierarchy = tree.hierarchy()?;
        let mut under_root = vec![false; tree.nodes.len()];
        for &index in &hierarchy.order {
            under_root[index] = root == Some(index)
                || hierarchy.parents[index].is_some_and(|parent| under_root[parent]);
        }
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
            root,
            root_is_runtime: root.is_some_and(|root| tree.nodes[root].category() == 3),
            under_root,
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
        let position = state.position_before_animation;
        let translated;
        let matrices = if let Some(animation) = &self.animation {
            &map_particles::sample_pose_with_position(
                sampler,
                animation,
                frame,
                day,
                objects,
                &mut state.locals,
                &mut state.euler,
                position.map(|position| (position.node, position.position)),
            )?
            .matrices
        } else if let Some(position) = position {
            if self.root_position_target()? != RootPositionTarget::Node(position.node) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "background Root position belongs to another prepared hierarchy",
                ));
            }
            // A static replacement Root carries identity rotation/scale. Its
            // absolute translation propagates to its exact subtree, including
            // the prepared light/camera matrix classes. No scene is reparsed.
            translated = self
                .matrices
                .iter()
                .enumerate()
                .map(|(index, matrix)| {
                    matrix.map(|mut matrix| {
                        if self.under_root[index] {
                            for axis in 0..3 {
                                matrix.base[axis][3] += position.position[axis];
                                matrix.world[axis][3] += position.position[axis];
                            }
                        }
                        matrix
                    })
                })
                .collect::<Vec<_>>();
            &translated
        } else {
            &self.matrices
        };
        Ok(matrices
            .get(index)
            .and_then(|m| m.as_ref())
            .map(|m| m.world))
    }
}
