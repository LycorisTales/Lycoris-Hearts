use crate::map_particles;
use lycoris_assets::{
    animation::{PoseKind, pose_kind},
    landscape, lights,
    transform::{self, ScaleFlagMode},
};
use lycoris_engine::{
    background::{
        VisibilityAttachment, VisibilityEmitter, VisibilityEngine, VisibilityInputs,
        VisibilityObject, VisibilityTree,
    },
    dynamics::{
        Matrix,
        tables::{self, WorldNodes},
    },
    world::{
        BackgroundPoseState, background_vibration::RootPositionTarget, map_object_animation::Frame,
        map_particles::PreparedAnimation,
    },
};
use lycoris_formats::{chain, fisp, rlf, ssf};
use std::{collections::HashMap, io, sync::Arc};

#[derive(Debug)]
pub(crate) struct Nodes {
    names: Vec<Vec<u8>>,
    /// The first object per NUL-terminated name.
    index: HashMap<Vec<u8>, usize>,
    /// The tree entry's +0x0E category and +0x0F type.
    classes: Vec<(u8, u8)>,
    /// The authored translation, rotation and scale channels the tree's
    /// standard parameter stores; category 3 keeps the identity the animated
    /// path starts from.
    locals: Vec<ssf::TransformChannels>,
    matrices: Vec<Option<transform::NodeMatrices>>,
    animation: Option<Arc<PreparedAnimation>>,
    /// Each node a bound track writes a position channel of.
    position_tracked: Vec<bool>,
    root: Option<usize>,
    root_is_runtime: bool,
    under_root: Vec<bool>,
    /// Each node's tree parent, as the standard parameter stores it.
    parents: Vec<Option<usize>>,
    /// The tree's world-list colliders and point constraints; None when it
    /// has none or they could not be read.
    dynamics_world: Option<Arc<WorldNodes>>,
    /// Why the world-list nodes could not be read.
    dynamics_world_error: Option<String>,
    /// Each world-list node's world with pivot as the tree builds it,
    /// collisions then constraints.
    dynamics_world_matrices: Vec<Option<Matrix>>,
    /// The tree as the object visibility writers read it, attach seeds
    /// included; None when it could not be built.
    visibility: Option<Arc<VisibilityTree>>,
}

#[cfg(test)]
#[path = "../tests/unit/background_nodes/dynamics_world_tests.rs"]
mod dynamics_world_tests;
#[cfg(test)]
#[path = "../tests/unit/background_nodes/vibration_tests.rs"]
mod vibration_tests;
#[cfg(test)]
#[path = "../tests/unit/background_nodes/visibility_tree_tests.rs"]
pub(crate) mod visibility_tree_tests;
impl Nodes {
    pub(crate) fn retained_bytes(&self) -> usize {
        let world_nodes = match &self.dynamics_world {
            Some(nodes) => std::mem::size_of::<WorldNodes>() + nodes.retained_bytes(),
            None => 0,
        };
        std::mem::size_of::<Self>()
            + self
                .visibility
                .as_ref()
                .map_or(0, |tree| tree.retained_bytes())
            + self.names.capacity() * std::mem::size_of::<Vec<u8>>()
            + self.names.iter().map(Vec::capacity).sum::<usize>()
            + self.index.capacity() * std::mem::size_of::<(Vec<u8>, usize)>()
            + self.index.keys().map(Vec::capacity).sum::<usize>()
            + self.classes.capacity() * std::mem::size_of::<(u8, u8)>()
            + self.locals.capacity() * std::mem::size_of::<ssf::TransformChannels>()
            + self.matrices.capacity() * std::mem::size_of::<Option<transform::NodeMatrices>>()
            + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
            + self.position_tracked.capacity() * std::mem::size_of::<bool>()
            + self.under_root.capacity() * std::mem::size_of::<bool>()
            + self.parents.capacity() * std::mem::size_of::<Option<usize>>()
            + world_nodes
            + self
                .dynamics_world_error
                .as_ref()
                .map_or(0, String::capacity)
            + self.dynamics_world_matrices.capacity() * std::mem::size_of::<Option<Matrix>>()
    }

    /// The tree's world-list nodes; an error when its tables could not be
    /// read.
    pub(crate) fn dynamics_world(&self) -> io::Result<Option<Arc<WorldNodes>>> {
        match &self.dynamics_world_error {
            Some(error) => Err(io::Error::new(io::ErrorKind::InvalidData, error.clone())),
            None => Ok(self.dynamics_world.clone()),
        }
    }
    pub(crate) fn contains(&self, name: &[u8; 16]) -> bool {
        self.position(name).is_some()
    }

    /// The first object whose name equals `name` through its NUL (16 bytes at
    /// most).
    fn position(&self, name: &[u8; 16]) -> Option<usize> {
        let end = name.iter().position(|byte| *byte == 0).unwrap_or(16);
        self.index.get(&name[..end]).copied()
    }

    /// The found object's parent as the tree left it: its tree parent, by
    /// that node's name.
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

    /// The found object's local translation, rotation and scale after the
    /// sampling [`Nodes::sample`] does: a SAF writes them through
    /// `state.locals`; a static map keeps the tree's channels, with the
    /// background Root's moved translation.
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

    /// The listed objects' local positions after the sampling
    /// [`Nodes::sample`] does, in list order; None when no bound track writes
    /// a position of any of them, so each keeps its created position.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn object_positions(
        &self,
        sampler: &mut Option<map_particles::Sampler>,
        map: u32,
        nodes: &[u32],
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        state: &mut BackgroundPoseState,
    ) -> io::Result<Option<Vec<[f32; 3]>>> {
        let Some(animation) = &self.animation else {
            return Ok(None);
        };
        let tracked = |node: &u32| {
            self.position_tracked
                .get(*node as usize)
                .copied()
                .unwrap_or(false)
        };
        if !nodes.iter().any(tracked) {
            return Ok(None);
        }
        if state.map != Some(map) {
            *state = BackgroundPoseState {
                map: Some(map),
                ..Default::default()
            };
        }
        let position = state.position_before_animation;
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
        nodes
            .iter()
            .map(|&node| {
                state
                    .locals
                    .get(node as usize)
                    .map(|local| local.position)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "background object outside the sampled local channels",
                        )
                    })
            })
            .collect::<io::Result<Vec<_>>>()
            .map(Some)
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
        // An unreadable tree registers nothing; the map keeps its other tables.
        let (dynamics_world, dynamics_world_error) = match tree_world_nodes(&tree, &segments) {
            Ok(nodes) => (nodes.map(Arc::new), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let dynamics_world_matrices = match dynamics_world.as_deref() {
            Some(nodes) => {
                world_node_matrices(&tree, nodes, &locals, &hierarchy.parents, &matrices)
            }
            None => Vec::new(),
        };
        let animation = saf
            .map(|b| map_particles::prepare_animation_bytes(scene, b.to_vec()))
            .transpose()?
            .flatten();
        let position_tracked = match animation.as_deref() {
            Some(animation) => position_tracked(animation, tree.nodes.len()),
            None => Vec::new(),
        };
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
            animation,
            position_tracked,
            root,
            root_is_runtime: root.is_some_and(|root| tree.nodes[root].category() == 3),
            under_root,
            parents: hierarchy.parents.clone(),
            dynamics_world,
            dynamics_world_error,
            dynamics_world_matrices,
            visibility: None,
        }))
    }

    pub(crate) fn visibility_tree(&self) -> Option<Arc<VisibilityTree>> {
        self.visibility.clone()
    }

    pub(crate) fn set_visibility_tree(&mut self, tree: Option<Arc<VisibilityTree>>) {
        self.visibility = tree;
    }

    /// The background animation's sampled visibility and runtime parent link
    /// per object after the sampling [`Nodes::sample`] does; a static map has
    /// neither.
    pub(crate) fn visibility_inputs(
        &self,
        sampler: &mut Option<map_particles::Sampler>,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        state: &mut BackgroundPoseState,
    ) -> io::Result<VisibilityInputs> {
        let mut inputs = VisibilityInputs::default();
        let Some(animation) = &self.animation else {
            return Ok(inputs);
        };
        if state.map != Some(map) {
            *state = BackgroundPoseState {
                map: Some(map),
                ..Default::default()
            };
        }
        let position = state.position_before_animation;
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
        visibility_inputs(
            animation,
            &sampled.pose,
            self.names.len(),
            |name| self.position(name),
            &mut inputs,
        )?;
        Ok(inputs)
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

    /// Every world-list node's world with pivot after the sampling
    /// [`Nodes::sample_worlds`] does, collisions then constraints. A SAF
    /// composes each node on its parent's sampled base; a static map moves
    /// the built matrices with the background Root.
    pub(crate) fn sample_dynamics_world(
        &self,
        sampler: &mut Option<map_particles::Sampler>,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        state: &mut BackgroundPoseState,
    ) -> io::Result<Vec<Option<Matrix>>> {
        let Some(nodes) = self.dynamics_world.as_deref() else {
            return Ok(Vec::new());
        };
        if state.map != Some(map) {
            *state = BackgroundPoseState {
                map: Some(map),
                ..Default::default()
            };
        }
        let position = state.position_before_animation;
        let entries = nodes.collisions.iter().chain(&nodes.constraints);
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
            let mode = if animation.authored_scale {
                ScaleFlagMode::Authored
            } else {
                ScaleFlagMode::ForceInherit
            };
            let locals = &state.locals;
            return Ok(entries
                .map(|entry| {
                    let index = entry.spec.node as usize;
                    let node = animation.nodes.get(index)?;
                    compose_world_node(
                        *locals.get(index)?,
                        node.pivot,
                        node.parent,
                        &sampled.matrices,
                        node.flags,
                        mode,
                    )
                })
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
        Ok(entries
            .zip(&self.dynamics_world_matrices)
            .map(|(entry, matrix)| {
                matrix.map(|mut matrix| {
                    let index = entry.spec.node as usize;
                    if let Some(shift) = shift
                        && self.under_root.get(index).copied().unwrap_or(false)
                    {
                        for axis in 0..3 {
                            matrix[axis][3] += shift[axis];
                        }
                    }
                    matrix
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

/// A model package's world-list nodes, from the tree its connect dynamics
/// read: the chain's first FSS segment. None when it has none or cannot be
/// read.
pub(crate) fn package_world_nodes(package: &[u8]) -> Option<WorldNodes> {
    let segments = chain::segments(package, super::SEGMENT_LIMIT).ok()?;
    let segment = segments.iter().find(|segment| segment.magic == *b"FSS\0")?;
    let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT).ok()?;
    tree_world_nodes(&tree, &segments).ok()?
}

/// A tree's world-list nodes. Its managers' tables are read first: a node a
/// manager claims never joins the lists. None when the tree has none.
pub(crate) fn tree_world_nodes<'a>(
    tree: &ssf::Tree<'a>,
    segments: &[chain::Segment<'a>],
) -> io::Result<Option<WorldNodes>> {
    let managers = tables::parse(tree, segments, tables::Limits::default())?;
    let nodes = tables::world_nodes(tree, segments, &managers)?;
    Ok((!nodes.is_empty()).then_some(nodes))
}

/// Each world-list node's world with pivot as the tree builds it.
fn world_node_matrices(
    tree: &ssf::Tree<'_>,
    nodes: &WorldNodes,
    locals: &[ssf::TransformChannels],
    parents: &[Option<usize>],
    matrices: &[Option<transform::NodeMatrices>],
) -> Vec<Option<Matrix>> {
    nodes
        .collisions
        .iter()
        .chain(&nodes.constraints)
        .map(|entry| {
            let index = entry.spec.node as usize;
            let node = tree.nodes.get(index)?;
            let pivot = node.pivot_transform().ok()?;
            compose_world_node(
                *locals.get(index)?,
                transform::created_transform(node.node_type(), pivot),
                *parents.get(index)?,
                matrices,
                node.authored_render_flags().ok()?,
                ScaleFlagMode::Authored,
            )
        })
        .collect()
}

/// A collider or constraint object's own matrix build: the plain hierarchy
/// matrix on its parent's base, then its pivot. None when the parent has no
/// matrix.
fn compose_world_node(
    local: ssf::TransformChannels,
    pivot: ssf::TransformChannels,
    parent: Option<usize>,
    matrices: &[Option<transform::NodeMatrices>],
    flags: u16,
    mode: ScaleFlagMode,
) -> Option<Matrix> {
    let parent = match parent {
        Some(parent) => Some(matrices.get(parent).copied().flatten()?.base),
        None => None,
    };
    let built = transform::compose_node(local, pivot, parent.as_ref(), flags, mode).ok()?;
    Some(built.world)
}

/// Grows `rows` to `count` entries.
fn sized<T: Clone>(rows: &mut Vec<Option<T>>, count: usize) -> io::Result<()> {
    if rows.len() < count {
        rows.try_reserve(count - rows.len())
            .map_err(io::Error::other)?;
        rows.resize(count, None);
    }
    Ok(())
}

/// Each node a bound track writes a position or position axis channel of.
fn position_tracked(animation: &PreparedAnimation, count: usize) -> Vec<bool> {
    let mut tracked = vec![false; count];
    let parsed = animation.parsed.animation();
    for (track, node) in animation.bindings.iter().enumerate() {
        let (Some(node), Some(track)) = (*node, parsed.tracks.get(track)) else {
            continue;
        };
        let writes = track.channels.iter().any(|channel| {
            matches!(
                pose_kind(channel),
                PoseKind::Position | PoseKind::PositionAxis(_)
            )
        });
        if writes && let Some(slot) = tracked.get_mut(node) {
            *slot = true;
        }
    }
    tracked
}

/// The sampled visibility (the last type 22..24 value written) and the
/// runtime parent link of each object a bound track drives.
pub(crate) fn visibility_inputs(
    animation: &PreparedAnimation,
    pose: &lycoris_assets::animation::Pose,
    count: usize,
    find: impl Fn(&[u8; 16]) -> Option<usize>,
    out: &mut VisibilityInputs,
) -> io::Result<()> {
    out.sampled.clear();
    out.links.clear();
    let bound = |track: usize| {
        animation
            .bindings
            .get(track)
            .copied()
            .flatten()
            .filter(|&node| node < count)
    };
    for scalar in pose.scalars() {
        if !matches!(scalar.type_id, 22..=24) {
            continue;
        }
        let Some(node) = bound(scalar.track) else {
            continue;
        };
        sized(&mut out.sampled, count)?;
        out.sampled[node] = Some(scalar.value);
    }
    for value in pose.named_values() {
        let (Some(node), Some(parent)) = (bound(value.track), find(&value.name)) else {
            continue;
        };
        let parent = u32::try_from(parent).map_err(io::Error::other)?;
        sized(&mut out.links, count)?;
        out.links[node] = Some(parent);
    }
    Ok(())
}

/// A map's first FSS tree as the object visibility writers read it, with
/// that tree's package offset and object count.
#[derive(Debug, Clone)]
pub struct PreparedVisibilityTree {
    tree: Arc<VisibilityTree>,
    tree_offset: usize,
    nodes: usize,
}

impl PreparedVisibilityTree {
    /// A tree built elsewhere, at its FSS segment's package offset.
    #[must_use]
    pub fn new(tree: Arc<VisibilityTree>, tree_offset: usize) -> Self {
        let nodes = tree.objects().len();
        Self {
            tree,
            tree_offset,
            nodes,
        }
    }

    #[must_use]
    pub fn tree(&self) -> &Arc<VisibilityTree> {
        &self.tree
    }

    #[must_use]
    pub fn tree_offset(&self) -> usize {
        self.tree_offset
    }

    #[must_use]
    pub fn nodes(&self) -> usize {
        self.nodes
    }

    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<VisibilityTree>() + self.tree.retained_bytes()
    }
}

/// The LCTP fields that link an emitter to its engine.
#[derive(Debug, Clone, Copy)]
struct EmitterLink {
    together: bool,
    partner: i32,
    follows: bool,
}

/// An emitter entry's link, or None when tree creation makes no emitter for
/// it: no LCTP segment, or parameters it refuses.
fn emitter_link(
    node: &ssf::Node<'_>,
    segments: &[chain::Segment<'_>],
) -> io::Result<Option<EmitterLink>> {
    let Some(index) = node.referenced_segment(segments)? else {
        return Ok(None);
    };
    let segment = &segments[index];
    if segment.magic != fisp::EMITTER_MAGIC {
        return Ok(None);
    }
    let parameters =
        lycoris_engine::particles::parameters::decode(segment.payload(), &mut Vec::new())?;
    Ok(parameters.map(|parameters| EmitterLink {
        together: parameters.together,
        partner: parameters.partner_node,
        follows: parameters.follow_node,
    }))
}

/// A map's first FSS tree as the object visibility writers read it: each
/// entry's presence, present parent, inheritance, gate, stored visibility,
/// child array and emitter engine, then the RLF groups' attachments and the
/// tree's LOD groups. None when the scene has no tree.
pub fn visibility_tree(
    scene: &[u8],
    terrain: Option<&[u8]>,
) -> io::Result<Option<PreparedVisibilityTree>> {
    let segments = chain::segments(scene, super::SEGMENT_LIMIT)?;
    let Some(segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
        return Ok(None);
    };
    let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
    let parents = tree.hierarchy()?.parents;
    let count = tree.nodes.len();
    let mut objects = Vec::new();
    objects.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut links = Vec::new();
    links.try_reserve_exact(count).map_err(io::Error::other)?;
    for (index, node) in tree.nodes.iter().enumerate() {
        let (category, node_type) = (node.category(), node.node_type());
        let standard = matches!(category, 0 | 2);
        let emitter = standard && node_type == 0x0a;
        let link = if emitter {
            emitter_link(node, &segments)?
        } else {
            None
        };
        let mut object = VisibilityObject::new(node.name.unwrap_or_default(), category, node_type);
        if emitter && link.is_none() {
            object.present = false;
        }
        object.inherits = node.authored_render_flags()? & 0x200 != 0;
        object.gated =
            standard && matches!(node_type, 1 | 6 | 8 | 9 | 0x0a) && node.attributes()? & 8 != 0;
        object.renderer = object.present && standard && matches!(node_type, 1 | 8);
        if standard && matches!(node_type, 1 | 6 | 8 | 9) {
            object.stored = node.floats::<1>(0x20)?[0];
        }
        object.child_count = node
            .data
            .get(0x0c..0x0e)
            .map_or(0, |raw| i16::from_le_bytes([raw[0], raw[1]]));
        object.children = tree
            .child_array(index)
            .into_iter()
            .map(|child| child as u32)
            .collect();
        objects.push(object);
        links.push(link);
    }
    let present: Vec<bool> = objects.iter().map(|object| object.present).collect();
    let present_parent = |index: usize| {
        parents[index]
            .filter(|&parent| present[parent])
            .map(|parent| parent as u32)
    };
    for (index, object) in objects.iter_mut().enumerate() {
        object.parent = present_parent(index);
    }
    // A together emitter shares the engine of its partner entry, resolved in
    // node order: a non-together partner's own, or the one an earlier
    // together partner was given.
    let mut owners: Vec<Option<u32>> = vec![None; count];
    let mut resolved = vec![false; count];
    for (index, link) in links.iter().enumerate() {
        let Some(link) = link else {
            continue;
        };
        if !link.together {
            let node = &tree.nodes[index];
            objects[index].emitter = Some(VisibilityEmitter {
                together: false,
                partner: None,
                engine: Some(VisibilityEngine {
                    parent: present_parent(index).filter(|_| link.follows),
                    inherits: node.authored_render_flags()? & 0x200 != 0,
                    gated: node.attributes()? & 8 != 0,
                }),
            });
            continue;
        }
        let target = usize::try_from(link.partner)
            .ok()
            .and_then(|partner| Some((partner, (*links.get(partner)?)?)));
        let partner = match target {
            Some((partner, other)) if !other.together => Some(partner as u32),
            Some((partner, _)) if resolved[partner] => owners[partner],
            _ => None,
        };
        owners[index] = partner;
        resolved[index] = true;
        objects[index].emitter = Some(VisibilityEmitter {
            together: true,
            partner,
            engine: None,
        });
    }
    let groups = match terrain {
        Some(bytes) => {
            let terrain = rlf::parse(bytes, super::LANDSCAPE_GROUPS, super::LANDSCAPE_TRIANGLES)?;
            let names: Vec<landscape::SceneObjectName<'_>> = tree
                .nodes
                .iter()
                .zip(&present)
                .map(|(node, &present)| landscape::SceneObjectName {
                    present,
                    name: node.name,
                })
                .collect();
            let mut groups = Vec::new();
            groups
                .try_reserve_exact(terrain.groups.len())
                .map_err(io::Error::other)?;
            for group in &terrain.groups {
                let kind = (group.flags & 7) as u8;
                let node = if kind < 4 {
                    match landscape::attachment_update(
                        group.flags,
                        group.id,
                        Some(&names),
                        super::NODE_LIMIT,
                    )? {
                        landscape::AttachmentUpdate::Attach { object_index, .. } => {
                            Some(object_index as u32)
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                groups.push(VisibilityAttachment {
                    kind,
                    id: group.id,
                    authored_hidden: group.flags & 0x8000 != 0,
                    node,
                });
            }
            groups
        }
        None => Vec::new(),
    };
    let lod = lycoris_engine::lod::groups(&tree, &segments, scene, |index| {
        Ok(transform::created_local_transform(&tree, index)?.position)
    })?;
    let visibility = VisibilityTree::from_objects(objects, groups)?.with_lod_groups(lod)?;
    Ok(Some(PreparedVisibilityTree {
        tree: Arc::new(visibility),
        tree_offset: segment.offset,
        nodes: count,
    }))
}
