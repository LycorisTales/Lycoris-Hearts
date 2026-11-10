use crate::map_particles;
use lycoris_assets::{lights, transform};
use lycoris_engine::world::{
    BackgroundPoseState, background_vibration::RootPositionTarget, map_object_animation::Frame,
    map_particles::PreparedAnimation,
};
use lycoris_formats::{chain, ssf};
use std::{collections::HashMap, io, sync::Arc};

#[derive(Debug)]
pub(crate) struct Nodes {
    names: Vec<Vec<u8>>,
    /// SearchName 239960's first object per NUL-terminated name.
    index: HashMap<Vec<u8>, usize>,
    /// The tree entry's +0x0E category and +0x0F type.
    classes: Vec<(u8, u8)>,
    /// The authored +0x20/+0x30/+0x40 channels CreateTree's
    /// SetStandardParameter 2328F8..232948 stores; category 3 keeps the
    /// identity the animated path starts from.
    locals: Vec<ssf::TransformChannels>,
    matrices: Vec<Option<transform::NodeMatrices>>,
    animation: Option<Arc<PreparedAnimation>>,
    root: Option<usize>,
    root_is_runtime: bool,
    under_root: Vec<bool>,
    /// Each node's tree parent, which SetStandardParameter stores at its
    /// +0x208 (2328B4..2328D0).
    parents: Vec<Option<usize>>,
}

#[cfg(test)]
#[path = "../tests/unit/background_nodes/vibration_tests.rs"]
mod vibration_tests;
impl Nodes {
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.names.capacity() * std::mem::size_of::<Vec<u8>>()
            + self.names.iter().map(Vec::capacity).sum::<usize>()
            + self.index.capacity() * std::mem::size_of::<(Vec<u8>, usize)>()
            + self.index.keys().map(Vec::capacity).sum::<usize>()
            + self.classes.capacity() * std::mem::size_of::<(u8, u8)>()
            + self.locals.capacity() * std::mem::size_of::<ssf::TransformChannels>()
            + self.matrices.capacity() * std::mem::size_of::<Option<transform::NodeMatrices>>()
            + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
            + self.under_root.capacity() * std::mem::size_of::<bool>()
            + self.parents.capacity() * std::mem::size_of::<Option<usize>>()
    }
    pub(crate) fn contains(&self, name: &[u8; 16]) -> bool {
        self.position(name).is_some()
    }

    /// SearchName 239960: the first object whose name equals `name` through
    /// its NUL (16 bytes at most).
    fn position(&self, name: &[u8; 16]) -> Option<usize> {
        let end = name.iter().position(|byte| *byte == 0).unwrap_or(16);
        self.index.get(&name[..end]).copied()
    }

    /// The found object's +0x208 as CreateTree left it: its tree parent
    /// (SetStandardParameter 2328B4..2328D0), by that node's name.
    pub(crate) fn tree_parent(&self, name: &[u8; 16]) -> Option<[u8; 16]> {
        let parent = (*self.parents.get(self.position(name)?)?)?;
        let name = self.names.get(parent)?;
        let end = name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(name.len());
        let mut key = [0u8; 16];
        for (slot, byte) in key.iter_mut().zip(&name[..end]) {
            *slot = *byte;
        }
        Some(key)
    }

    /// The found object's tree entry category (+0x0E) and type (+0x0F).
    pub(crate) fn class(&self, name: &[u8; 16]) -> Option<(u8, u8)> {
        self.classes.get(self.position(name)?).copied()
    }

    /// The found object's local +0x20 translation, +0x30 rotation and +0x40
    /// scale after the sampling [`Nodes::sample`] does: a SAF writes them
    /// through `state.locals`; a static map keeps CreateTree's channels, with
    /// the background Root's moved translation.
    pub(crate) fn object_locals(
        &self,
        sampler: &mut Option<map_particles::Sampler>,
        map: u32,
        name: &[u8; 16],
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        state: &mut BackgroundPoseState,
    ) -> io::Result<Option<ssf::TransformChannels>> {
        let Some(index) = self.position(name) else {
            return Ok(None);
        };
        if state.map != Some(map) {
            *state = BackgroundPoseState {
                map: Some(map),
                ..Default::default()
            };
        }
        let position = state.position_before_animation;
        if let Some(animation) = &self.animation {
            map_particles::sample_pose_with_position(
                sampler,
                animation,
                frame,
                day,
                objects,
                &mut state.locals,
                &mut state.euler,
                position.map(|position| (position.node, position.position)),
            )?;
            return state.locals.get(index).copied().map(Some).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "background object outside the sampled local channels",
                )
            });
        }
        let mut local = self.locals[index];
        if let Some(position) = position {
            if self.root_position_target()? != RootPositionTarget::Node(position.node) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "background Root position belongs to another prepared hierarchy",
                ));
            }
            if position.node == index {
                local.position = position.position;
            }
        }
        Ok(Some(local))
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
        let names = tree
            .nodes
            .iter()
            .map(|n| n.name.unwrap_or_default().to_vec())
            .collect::<Vec<_>>();
        let mut index = HashMap::new();
        for (position, name) in names.iter().enumerate() {
            let name = &name[..name.len().min(16)];
            let end = name
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(name.len());
            index.entry(name[..end].to_vec()).or_insert(position);
        }
        let locals = tree
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                Ok(if node.category() == 3 {
                    ssf::TransformChannels {
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        position: [0.0; 3],
                        scale: [1.0; 3],
                    }
                } else {
                    transform::created_local_transform(&tree, index)?
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Some(Self {
            names,
            index,
            classes: tree
                .nodes
                .iter()
                .map(|node| (node.category(), node.node_type()))
                .collect(),
            locals,
            matrices,
            animation: saf
                .map(|b| map_particles::prepare_animation_bytes(scene, b.to_vec()))
                .transpose()?
                .flatten(),
            root,
            root_is_runtime: root.is_some_and(|root| tree.nodes[root].category() == 3),
            under_root,
            parents: hierarchy.parents.clone(),
        }))
    }
    /// Every node's world after the sampling [`Nodes::sample`] does, in tree
    /// order: the auto-focus depth query places the map's meshes by them.
    pub(crate) fn sample_worlds(
        &self,
        sampler: &mut Option<map_particles::Sampler>,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        state: &mut BackgroundPoseState,
    ) -> io::Result<Vec<Option<lycoris_engine::dynamics::Matrix>>> {
        if state.map != Some(map) {
            *state = BackgroundPoseState {
                map: Some(map),
                ..Default::default()
            };
        }
        let position = state.position_before_animation;
        if let Some(animation) = &self.animation {
            let sampled = map_particles::sample_pose_with_position(
                sampler,
                animation,
                frame,
                day,
                objects,
                &mut state.locals,
                &mut state.euler,
                position.map(|position| (position.node, position.position)),
            )?;
            return Ok(sampled
                .matrices
                .iter()
                .map(|matrix| matrix.as_ref().map(|matrix| matrix.world))
                .collect());
        }
        let shift = match position {
            Some(position) => {
                if self.root_position_target()? != RootPositionTarget::Node(position.node) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "background Root position belongs to another prepared hierarchy",
                    ));
                }
                Some(position.position)
            }
            None => None,
        };
        Ok(self
            .matrices
            .iter()
            .enumerate()
            .map(|(index, matrix)| {
                matrix.map(|mut matrix| {
                    if let Some(shift) = shift
                        && self.under_root[index]
                    {
                        for axis in 0..3 {
                            matrix.world[axis][3] += shift[axis];
                        }
                    }
                    matrix.world
                })
            })
            .collect())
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
        let Some(index) = self.position(name) else {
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
