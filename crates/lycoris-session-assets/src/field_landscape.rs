//! Prepared SSF attachment state for the field landscape.
use crate::map_particles;
use lycoris_assets::{landscape, lights, transform};
use lycoris_engine::{background, world::map_object_animation::Frame};
use lycoris_formats::{chain, rlf, ssf};
use std::{io, sync::Arc};

struct Node {
    name: Vec<u8>,
    parent: Option<usize>,
    /// The tree entry's +0x0E category and +0x0F type, which decide whether a
    /// slot's no-render flag reaches the object.
    class: (u8, u8),
}

pub(crate) struct Binding {
    height_grids: crate::dnal_height::HeightGrids,
    nodes: Arc<[Node]>,
    attachments: Arc<[Option<usize>]>,
    authored: Arc<[landscape::GroupState]>,
    group_ids: Arc<[u8]>,
    /// Each group is the first of its kind (low two bits) and id, the one
    /// the group lookup finds.
    first: Arc<[bool]>,
    static_positions: Arc<[Option<[f32; 3]>]>,
    animation: Option<Arc<lycoris_engine::world::map_particles::PreparedAnimation>>,
    /// Slot 0's tree as the object visibility writers read it; the attached
    /// objects' bit 0x40 comes from it.
    visibility: Option<Arc<background::VisibilityTree>>,
    sampler: Option<map_particles::Sampler>,
    locals: Vec<ssf::TransformChannels>,
    euler: [f32; 3],
}
impl Clone for Binding {
    fn clone(&self) -> Self {
        let mut height_grids = self.height_grids.clone();
        height_grids.reset();
        Self {
            height_grids,
            nodes: self.nodes.clone(),
            attachments: self.attachments.clone(),
            authored: self.authored.clone(),
            group_ids: self.group_ids.clone(),
            first: self.first.clone(),
            static_positions: self.static_positions.clone(),
            animation: self.animation.clone(),
            visibility: self.visibility.clone(),
            sampler: None,
            locals: Vec::new(),
            euler: [0.0; 3],
        }
    }
}

impl Binding {
    pub(crate) fn capture_runtime(
        &self,
        out: &mut lycoris_engine::world::field_landscape::Runtime,
    ) {
        out.binding = true;
        self.height_grids.capture_runtime(&mut out.grids);
        out.locals.clone_from(&self.locals);
        out.euler = self.euler;
    }

    pub(crate) fn validate_runtime(
        &self,
        saved: &lycoris_engine::world::field_landscape::Runtime,
    ) -> io::Result<()> {
        saved.validate_bounds()?;
        if !saved.binding || (!saved.locals.is_empty() && saved.locals.len() != self.nodes.len()) {
            return Err(io::Error::other(
                "restored terrain channels differ from prepared source",
            ));
        }
        self.height_grids.validate_runtime(&saved.grids)
    }

    pub(crate) fn restore_runtime(
        &mut self,
        saved: &lycoris_engine::world::field_landscape::Runtime,
    ) {
        self.height_grids.restore_runtime(&saved.grids);
        self.locals.clone_from(&saved.locals);
        self.euler = saved.euler;
        self.sampler = None;
    }

    pub(crate) fn reset(&mut self) {
        self.height_grids.reset();
        self.sampler = None;
        self.locals.clear();
        self.euler = [0.0; 3];
    }
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.height_grids.retained_bytes()
            + std::mem::size_of_val(self.nodes.as_ref())
            + self.nodes.iter().map(|n| n.name.capacity()).sum::<usize>()
            + std::mem::size_of_val(self.attachments.as_ref())
            + std::mem::size_of_val(self.authored.as_ref())
            + self.group_ids.len()
            + self.first.len()
            + std::mem::size_of_val(self.static_positions.as_ref())
            + self.animation.as_ref().map_or(0, |a| a.retained_bytes())
            + self
                .visibility
                .as_ref()
                .map_or(0, |tree| tree.retained_bytes())
            + self.sampler.as_ref().map_or(0, |s| s.retained_bytes())
            + self.locals.capacity() * std::mem::size_of::<ssf::TransformChannels>()
    }
    pub(crate) fn prepare(
        landscape: &rlf::Landscape<'_>,
        scene: &[u8],
        saf: Option<Vec<u8>>,
        visibility: Option<Arc<background::VisibilityTree>>,
    ) -> io::Result<Self> {
        let segments = chain::segments(scene, super::SEGMENT_LIMIT)?;
        let mut trees = segments.iter().filter(|segment| segment.magic == *b"FSS\0");
        let segment = trees
            .next()
            .ok_or_else(|| io::Error::other("field terrain has no SSF tree"))?;
        if trees.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "field terrain multi-SSF attachment untranscribed",
            ));
        }
        let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
        let hierarchy = tree.hierarchy()?;
        let nodes = tree
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| Node {
                name: node.name.unwrap_or_default().to_vec(),
                parent: hierarchy.parents[index],
                class: (node.category(), node.node_type()),
            })
            .collect::<Vec<_>>();
        let authored = landscape
            .groups
            .iter()
            .map(landscape::GroupState::from_authored)
            .collect::<io::Result<Vec<_>>>()?;
        // A tree from another incarnation of the scene is not this binding's.
        let visibility = visibility.filter(|tree| {
            tree.objects().len() == nodes.len() && tree.groups().len() == landscape.groups.len()
        });
        let attachments = match &visibility {
            Some(tree) => tree
                .groups()
                .iter()
                .map(|group| group.node.map(|node| node as usize))
                .collect::<Vec<_>>(),
            None => {
                let names = nodes
                    .iter()
                    .map(|node| landscape::SceneObjectName {
                        present: true,
                        name: Some(&node.name),
                    })
                    .collect::<Vec<_>>();
                landscape
                    .groups
                    .iter()
                    .map(|group| {
                        Ok(
                            match landscape::attachment_update(
                                group.flags,
                                group.id,
                                Some(&names),
                                super::NODE_LIMIT,
                            )? {
                                landscape::AttachmentUpdate::Attach { object_index, .. } => {
                                    Some(object_index)
                                }
                                _ => None,
                            },
                        )
                    })
                    .collect::<io::Result<Vec<_>>>()?
            }
        };
        let matrices = lights::evaluate_tree(
            &tree,
            &segments,
            transform::translated_root([0.0; 3])?,
            transform::ScaleFlagMode::Authored,
            super::NODE_LIMIT,
        )?;
        let height_grids = crate::dnal_height::HeightGrids::prepare(&tree, &segments, &matrices)?;
        let static_positions = matrices
            .iter()
            .map(|matrix| {
                matrix
                    .as_ref()
                    .map(|matrix| [matrix.world[0][3], matrix.world[1][3], matrix.world[2][3]])
            })
            .collect();
        let animation = saf
            .map(|bytes| map_particles::prepare_animation_bytes(scene, bytes))
            .transpose()?
            .flatten();
        Ok(Self {
            height_grids,
            nodes: nodes.into(),
            attachments: attachments.into(),
            authored: authored.into(),
            group_ids: landscape.groups.iter().map(|group| group.id).collect(),
            first: first_headers(&landscape.groups),
            static_positions,
            animation,
            visibility,
            sampler: None,
            locals: Vec::new(),
            euler: [0.0; 3],
        })
    }

    pub(crate) fn height(&self, point: [f32; 3], max_distance: f32) -> io::Result<Option<f32>> {
        self.height_grids.height(point, max_distance)
    }

    /// The group attached a scene object, whose hidden bits decide the
    /// group's at every query.
    pub(crate) fn attaches(&self, index: usize) -> bool {
        self.attachments.get(index).is_some_and(Option::is_some)
    }

    /// Follows two parent links from the selected RLF attachment, then reads
    /// the first parent's world translation.
    pub(crate) fn water_surface_height(
        &mut self,
        group: u8,
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
    ) -> io::Result<Option<f32>> {
        let Some(node) = self.attachments.get(usize::from(group)).copied().flatten() else {
            return Ok(None);
        };
        let Some(parent) = self.nodes.get(node).and_then(|node| node.parent) else {
            return Ok(None);
        };
        if self
            .nodes
            .get(parent)
            .and_then(|node| node.parent)
            .is_none()
        {
            return Ok(None);
        }
        let point = if let Some(animation) = &self.animation {
            let sampled = map_particles::sample_pose(
                &mut self.sampler,
                animation,
                frame,
                day,
                objects,
                &mut self.locals,
                &mut self.euler,
            )?;
            sampled
                .matrices
                .get(parent)
                .and_then(Option::as_ref)
                .map(|matrix| [matrix.world[0][3], matrix.world[1][3], matrix.world[2][3]])
        } else {
            self.static_positions.get(parent).copied().flatten()
        };
        point
            .map(|point| point[1])
            .ok_or_else(|| io::Error::other("water surface parent matrix is unavailable"))
            .map(Some)
    }

    /// Query-time refresh retains a hidden attached group's previous origin.
    /// Evaluate into targets, then the ground transaction publishes each target
    /// immediately before querying that group instead of mutating all groups.
    pub(crate) fn update_query_targets(
        &mut self,
        states: &mut [landscape::GroupState],
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        map: u32,
        view: background::ObjectVisibilityView<'_>,
    ) -> io::Result<()> {
        let previous = states.to_vec();
        self.update(states, frame, day, objects, map, view)?;
        for (index, state) in states.iter_mut().enumerate() {
            if self.attachments[index].is_some() && state.flags & 0x8000 != 0 {
                state.origin = previous[index].origin;
            }
        }
        Ok(())
    }

    pub(crate) fn update(
        &mut self,
        states: &mut [landscape::GroupState],
        frame: Option<f32>,
        day: f32,
        objects: &[Frame],
        map: u32,
        view: background::ObjectVisibilityView<'_>,
    ) -> io::Result<()> {
        if states.len() != self.authored.len() || self.first.len() != self.authored.len() {
            return Err(io::Error::other("field terrain binding count mismatch"));
        }
        let sampled = self
            .animation
            .as_ref()
            .map(|animation| {
                map_particles::sample_pose(
                    &mut self.sampler,
                    animation,
                    frame,
                    day,
                    objects,
                    &mut self.locals,
                    &mut self.euler,
                )
            })
            .transpose()?;
        if let Some(sampled) = &sampled {
            self.height_grids.update(&sampled.matrices)?;
        }
        // The attached objects' bit 0x40 reads the tree; a gated object also
        // reads this frame's animation.
        let mut inputs = background::VisibilityInputs::default();
        if let Some(tree) = &self.visibility {
            let attached = || self.attachments.iter().flatten().map(|&node| node as u32);
            if attached().next().is_some() {
                inputs.rates.extend_from_slice(view.rates);
            }
            if let (Some(sampled), Some(animation)) = (&sampled, &self.animation)
                && attached().any(|node| tree.needs_inputs(node))
            {
                crate::background_nodes::visibility_inputs(
                    animation,
                    &sampled.pose,
                    tree.objects().len(),
                    |name| tree.find(name).map(|node| node as usize),
                    &mut inputs,
                )?;
            }
        }
        for (index, state) in states.iter_mut().enumerate() {
            let hidden = apply_group_writes(
                state,
                self.authored[index],
                self.group_ids[index],
                self.first[index],
                view.landscape,
            );
            let Some(node_index) = self.attachments[index] else {
                continue;
            };
            // A height query reads the object's hidden bits (0x41) every time:
            // bit 0 comes from the slot's no-render flag and the later
            // background-zone change per object class and name, bit 0x40 from
            // the object's visibility writes, seeds and animation.
            let node = &self.nodes[node_index];
            let no_render =
                view.requests
                    .object_no_render(0, &node.name, node.class.0, node.class.1);
            let object_hidden = match &self.visibility {
                Some(tree) => {
                    no_render
                        || tree.hidden_40(node_index as u32, false, &inputs, view.objects, map)?
                }
                None => hidden || no_render,
            };
            let position = if let Some(sampled) = &sampled {
                sampled
                    .matrices
                    .get(node_index)
                    .and_then(Option::as_ref)
                    .map(|matrix| [matrix.world[0][3], matrix.world[1][3], matrix.world[2][3]])
            } else {
                self.static_positions[node_index]
            };
            state.refresh_attachment(Some(if object_hidden { 0x40 } else { 0 }), || {
                position.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "attached field terrain world matrix unresolved",
                    )
                })
            })?;
        }
        Ok(())
    }
}

/// Whether each group is the first of its kind (low two bits) and id, the
/// one the group lookup finds.
pub(crate) fn first_headers(groups: &[rlf::Group<'_>]) -> Arc<[bool]> {
    let mut first = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        let found = landscape::group_header_index(groups, (group.flags & 3) as u8, group.id);
        first.push(found == Some(index));
    }
    first.into()
}

/// Command 0x49's origin and the last Command 0x48 or selectable-group write
/// reach the first header of each kind and id; the header otherwise keeps
/// `base`, its authored words. Returns the hidden bit.
pub(crate) fn apply_group_writes(
    state: &mut landscape::GroupState,
    base: landscape::GroupState,
    id: u8,
    first: bool,
    writes: &background::LandscapeVisibility,
) -> bool {
    *state = base;
    let target = (0, (base.flags & 3) as u8, id);
    let reaches = |slot: u8, kind: u8, id: u8| first && (slot, kind, id) == target;
    if let Some(op) = writes
        .positions()
        .iter()
        .find(|op| reaches(op.slot, op.kind, op.id))
    {
        state.origin = op.position();
    }
    let hidden = writes
        .ops()
        .iter()
        .rev()
        .find(|op| reaches(op.slot, op.kind, op.id))
        .map_or(state.flags & 0x8000 != 0, |op| op.hidden);
    if hidden {
        state.flags |= 0x8000;
    } else {
        state.flags &= 0x7fff;
    }
    hidden
}

#[cfg(test)]
#[path = "../tests/unit/field_landscape/tests.rs"]
mod tests;
