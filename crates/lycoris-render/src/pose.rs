use lycoris_assets::animation::{self, Pose, RawSample, Scratch};
use lycoris_formats::{
    fas::{Animation, Channel},
    ssf::{self, TransformChannels},
};
use std::io;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[cfg(test)]
#[path = "../tests/unit/pose/camera_alpha_tests.rs"]
mod camera_alpha_tests;

pub const NAME_BYTES: usize = 16;

pub const NODE_NAME_HASH: usize = 0x84;

pub const VISIBILITY_THRESHOLD: f32 = 0.5;

pub(crate) fn actor_motion_proxy_name(name: &[u8]) -> bool {
    name.get(..7) == Some(b"MoveBox") && name.get(7).is_none_or(|byte| *byte == 0)
}

pub fn name_hash(name: &[u8]) -> u32 {
    let mut hash = 0i32;
    for byte in name.iter().take(NAME_BYTES) {
        let value = i32::from(*byte as i8);
        if value == 0 {
            break;
        }
        hash = hash.wrapping_add(value);
    }
    hash as u32
}

fn names_equal(a: &[u8], b: &[u8], n: usize) -> bool {
    for index in 0..n {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        if left != right {
            return false;
        }
        if left == 0 {
            return true;
        }
    }
    true
}

/// The node record's stored name hash, `None` when the record is too short to
/// hold one — in which case the engine would read past it, and this module
/// declines the candidate instead.
fn stored_hash(node: &ssf::Node<'_>) -> Option<u32> {
    let bytes = node.data.get(NODE_NAME_HASH..NODE_NAME_HASH + 4)?;
    let mut word = [0u8; 4];
    word.copy_from_slice(bytes);
    Some(u32::from_le_bytes(word))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackBinding {
    pub track: usize,
    pub node: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bindings {
    pub tracks: Vec<TrackBinding>,

    pub cursor: usize,
}

pub fn bind_tracks(
    tree: &ssf::Tree<'_>,
    animation: &Animation<'_>,
) -> io::Result<Vec<TrackBinding>> {
    Ok(bind_tracks_cached(tree, animation, 0)?.tracks)
}

/// [`bind_tracks`] starting from an arbitrary handler cursor, reporting where
/// the cursor ends.
pub fn bind_tracks_cached(
    tree: &ssf::Tree<'_>,
    animation: &Animation<'_>,
    start_cursor: usize,
) -> io::Result<Bindings> {
    let count = tree.nodes.len();
    let mut cursor = start_cursor;
    let mut out = Vec::new();
    out.try_reserve_exact(animation.tracks.len())
        .map_err(io::Error::other)?;
    for (track_index, track) in animation.tracks.iter().enumerate() {
        let mut found = None;
        if count != 0 {
            let hash = if track.name_hash == 0 {
                name_hash(&track.name)
            } else {
                track.name_hash
            };
            let mut at = cursor.min(count - 1);
            for _ in 0..count {
                let matched = tree.nodes.get(at).is_some_and(|node| {
                    node.name.is_some_and(|name| {
                        stored_hash(node) == Some(hash)
                            && names_equal(&track.name, name, NAME_BYTES)
                    })
                });
                if matched {
                    cursor = at;
                    found = Some(at);
                    break;
                }
                at += 1;
                if at >= count {
                    at = 0;
                }
            }
        }
        out.push(TrackBinding {
            track: track_index,
            node: found,
        });
    }
    Ok(Bindings {
        tracks: out,
        cursor,
    })
}

/// Something the pose could not answer, reported rather than guessed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoseDiagnostic {
    pub track: Option<usize>,
    pub channel: Option<usize>,
    pub type_id: Option<i16>,
    pub message: String,
}

/// Everything one sampled frame writes into one node.
///
/// Absent fields mean "the animation does not drive this", not "the animation
/// drives it to the authored value": the difference decides whether the node's
/// own stored value still applies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodePose {
    pub visibility: Option<f32>,

    pub visibility_gate_enabled: bool,
    /// The object's sticky bit 0x40 from a forced visibility, which hides it
    /// while the gate is clear (the update recomputes the bit only through the
    /// gate).
    pub hidden_6c_40: bool,

    pub colour_rate: [f32; 4],
    /// Whether anything wrote the rate at all. A rate of exactly one is not the
    /// same as no rate for reporting, though it is for arithmetic.
    pub colour_rate_written: bool,
    /// Publication has already combined the actor's extra programmable alpha
    /// into this renderer value. LIGHTSTATE must not multiply that slot again.
    pub extra_alpha_applied: bool,
    /// The renderer's persistence bits 0..1, independently of colour.
    pub persistence_flags_59d: Option<u8>,

    pub rgba_colour: Option<[f32; 3]>,
    /// The same quad's w.
    pub rgba_alpha: Option<f32>,

    pub rgba_components: [Option<f32>; 4],

    pub target_roll: Option<f32>,

    pub uv_modifier: [Option<f32>; 2],

    pub wave_filter: crate::wave_filter::Control,

    pub block_filter: crate::block_filter::Control,

    pub position: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub scale: Option<[f32; 3]>,

    pub scale_axis: [Option<f32>; 3],

    pub link_parent: Option<usize>,
    /// Types 10/11: one lane of the current position, deliberately partial.
    pub position_axis: [Option<f32>; 3],

    pub texture_shift: [Option<f32>; 4],
}

impl Default for NodePose {
    fn default() -> Self {
        Self {
            visibility: None,
            visibility_gate_enabled: false,
            hidden_6c_40: false,
            colour_rate: [1.0; 4],
            colour_rate_written: false,
            extra_alpha_applied: false,
            persistence_flags_59d: None,
            rgba_colour: None,
            rgba_alpha: None,
            rgba_components: [None; 4],
            target_roll: None,
            uv_modifier: [None; 2],
            wave_filter: crate::wave_filter::Control::default(),
            block_filter: crate::block_filter::Control::default(),
            position: None,
            rotation: None,
            scale: None,
            scale_axis: [None; 3],
            link_parent: None,
            position_axis: [None; 3],
            texture_shift: [None; 4],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MorphWrite {
    pub track: usize,
    pub channel: usize,

    pub node: usize,
    /// [`lycoris_formats::physique::MorphTarget::id`].
    pub target_id: u32,
    pub weight: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureWrite {
    pub node: usize,
    pub name: [u32; 2],
    pub type_id: i16,
    pub axis: u8,
    pub value: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteWrite {
    pub track: usize,
    pub channel: usize,
    pub node: usize,
    pub name: [u32; 2],
    pub variant: i32,
    pub value: f32,
}

impl NodePose {
    pub fn rgba_scale(&self, authored: [f32; 4]) -> [f32; 4] {
        let mut result = authored;
        if let Some(rgb) = self.rgba_colour {
            result[..3].copy_from_slice(&rgb);
        }
        if let Some(alpha) = self.rgba_alpha {
            result[3] = alpha;
        }
        for (lane, value) in self.rgba_components.iter().enumerate() {
            if let Some(value) = value {
                result[lane] = *value;
            }
        }
        result
    }

    pub fn effective_colour_rate(&self) -> [f32; 4] {
        self.colour_rate
    }

    pub fn extends_transparent(&self) -> bool {
        self.effective_colour_rate()[3] < 1.0
    }

    pub fn local_transform(&self, authored: TransformChannels) -> TransformChannels {
        let mut out = authored;
        if let Some(position) = self.position {
            out.position = position;
        }
        if let Some(rotation) = self.rotation {
            out.rotation = rotation;
        }
        if let Some(scale) = self.scale {
            out.scale = scale;
        }
        for (lane, value) in self.scale_axis.iter().enumerate() {
            if let (Some(value), Some(slot)) = (value, out.scale.get_mut(lane)) {
                *slot = *value;
            }
        }
        for (lane, value) in self.position_axis.iter().enumerate() {
            if let (Some(value), Some(slot)) = (value, out.position.get_mut(lane)) {
                *slot = *value;
            }
        }
        out
    }
}

/// One frame of one animation, resolved onto one FSS tree's nodes.
///
/// [`ScenePose::stored`] is the identity: every node keeps its authored state,
/// which is what [`crate::scene::build_package`] has always built.
#[derive(Debug, Default, Clone)]
pub struct ScenePose {
    shadow_publication: Option<lycoris_engine::animation_shadow::ShadowPublication>,
    /// SC4A writes the category3 map root's complete hierarchy transform.
    /// Character roots use supplied placement plus their retained local scale.
    background_runtime_root: Option<usize>,
    /// Package offset of the `FSS\0` segment this pose was resolved against, so
    /// it cannot be applied to a different tree of the same package by
    /// accident. `None` for [`ScenePose::stored`], which applies to any tree
    /// because it changes nothing.
    tree_offset: Option<usize>,
    nodes: Vec<NodePose>,
    /// Final connect-dynamics matrices keyed by provider FSS node index.
    dynamics: Vec<Option<lycoris_assets::transform::NodeMatrices>>,
    bindings: Vec<TrackBinding>,
    cursor: usize,
    morph: Vec<MorphWrite>,
    /// Wave modifier grids published by the engine's level-11 Run.
    waves: Vec<lycoris_engine::wave_modifier::WavePresentation>,
    texture: Vec<TextureWrite>,
    palette: Vec<PaletteWrite>,
    diagnostics: Vec<PoseDiagnostic>,
    frame: f32,
    refusals: usize,
}

impl ScenePose {
    pub(crate) fn set_background_runtime_root(&mut self, node: usize) -> io::Result<()> {
        if node >= self.nodes.len() {
            return Err(invalid("background runtime root is outside its pose"));
        }
        self.background_runtime_root = Some(node);
        Ok(())
    }

    pub fn background_runtime_root(&self) -> Option<usize> {
        self.background_runtime_root
    }

    pub fn runtime_root_matrix(
        &self,
        node: usize,
        supplied: lycoris_assets::transform::NodeMatrices,
    ) -> io::Result<lycoris_assets::transform::NodeMatrices> {
        // A constructed object sets quaternion W and scale XYZ to 1; the
        // replacement map Root is a constructed hierarchy object, not authored
        // FSS PRS.
        let identity = TransformChannels {
            rotation: [0.0, 0.0, 0.0, 1.0],
            position: [0.0; 3],
            scale: [1.0; 3],
        };
        if self.background_runtime_root != Some(node) {
            // Character placement already owns position/posture. Its runtime
            // hierarchy object's scale is independent of that placement: the
            // battle line stretches a unit model between formation members.
            let scale = self.node(node).local_transform(identity).scale;
            let mut result = supplied;
            for matrix in [&mut result.base, &mut result.world] {
                for row in matrix.iter_mut().take(3) {
                    for (value, scale) in row.iter_mut().take(3).zip(scale) {
                        *value *= scale;
                    }
                }
            }
            return Ok(result);
        }
        lycoris_assets::transform::compose_node(
            self.node(node).local_transform(identity),
            identity,
            None,
            lycoris_assets::transform::CONSTRUCTED_OBJECT_FLAGS,
            lycoris_assets::transform::ScaleFlagMode::Authored,
        )
    }

    pub fn set_shadow_publication(
        &mut self,
        publication: &lycoris_engine::animation_shadow::ShadowPublication,
    ) -> io::Result<()> {
        let mut copied = publication.clone();
        copied.objects.clear();
        copied
            .objects
            .try_reserve_exact(publication.objects.len())
            .map_err(io::Error::other)?;
        copied.objects.extend_from_slice(&publication.objects);
        self.shadow_publication = Some(copied);
        Ok(())
    }

    pub fn shadow_publication(
        &self,
    ) -> Option<&lycoris_engine::animation_shadow::ShadowPublication> {
        self.shadow_publication.as_ref()
    }

    pub fn with_measured_node_rotation(
        &self,
        tree_offset: usize,
        node_count: usize,
        node_index: usize,
        rotation: [f32; 4],
    ) -> io::Result<Self> {
        let mut posed = self.clone();
        posed.set_node_rotation(tree_offset, node_count, node_index, rotation)?;
        Ok(posed)
    }

    /// Write one node's local rotation, as a billboard's Run does.
    pub fn set_node_rotation(
        &mut self,
        tree_offset: usize,
        node_count: usize,
        node_index: usize,
        rotation: [f32; 4],
    ) -> io::Result<()> {
        if !self.applies_to(tree_offset) {
            return Err(invalid("rotation belongs to another FSS tree"));
        }
        if node_index >= node_count {
            return Err(invalid("rotation node is outside the FSS tree"));
        }
        if !rotation.iter().all(|lane| lane.is_finite()) {
            return Err(invalid("rotation has a nonfinite lane"));
        }
        if self.tree_offset.is_none() {
            self.tree_offset = Some(tree_offset);
        }
        self.nodes
            .try_reserve(node_count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(node_count, NodePose::default());
        self.nodes[node_index].rotation = Some(rotation);
        Ok(())
    }

    /// Publish the retained IDOM UV modifier pair for one exact FSS object.
    /// This is separate from the polygon object's shader UV shift.
    pub fn set_node_uv_modifier(
        &mut self,
        tree_offset: usize,
        node_count: usize,
        node_index: usize,
        lanes: [f32; 2],
    ) -> io::Result<()> {
        if !self.applies_to(tree_offset) {
            return Err(invalid("UV modifier belongs to another FSS tree"));
        }
        if node_index >= node_count {
            return Err(invalid("UV modifier node is outside the FSS tree"));
        }
        if !lanes.iter().all(|lane| lane.is_finite()) {
            return Err(invalid("UV modifier has a nonfinite lane"));
        }
        if self.tree_offset.is_none() {
            self.tree_offset = Some(tree_offset);
        }
        self.nodes
            .try_reserve(node_count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(node_count, NodePose::default());
        self.nodes[node_index].uv_modifier = lanes.map(Some);
        Ok(())
    }

    pub fn set_node_eye_uv(
        &mut self,
        tree_offset: usize,
        node_count: usize,
        node_index: usize,
        pair: [f32; 2],
    ) -> io::Result<()> {
        if !self.applies_to(tree_offset) {
            return Err(invalid("eye UV belongs to another FSS tree"));
        }
        if node_index >= node_count {
            return Err(invalid("eye UV node is outside the FSS tree"));
        }
        if !pair.iter().all(|lane| lane.is_finite()) {
            return Err(invalid("eye UV has a nonfinite lane"));
        }
        if self.tree_offset.is_none() {
            self.tree_offset = Some(tree_offset);
        }
        self.nodes
            .try_reserve(node_count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(node_count, NodePose::default());
        self.nodes[node_index].texture_shift[0] = Some(pair[0]);
        self.nodes[node_index].texture_shift[1] = Some(pair[1]);
        Ok(())
    }

    /// Inspection-only selected mesh constructor quad comparison. The caller
    /// retains the sampled pose, transforms and all other renderer objects.
    pub fn set_node_colour_rate(
        &mut self,
        tree_offset: usize,
        node_count: usize,
        node_index: usize,
        rgba: [f32; 4],
    ) -> io::Result<()> {
        if !self.applies_to(tree_offset) {
            return Err(invalid("colour rate belongs to another FSS tree"));
        }
        if node_index >= node_count {
            return Err(invalid("colour rate node is outside the FSS tree"));
        }
        if !rgba.iter().all(|lane| lane.is_finite()) {
            return Err(invalid("colour rate has a nonfinite lane"));
        }
        if self.tree_offset.is_none() {
            self.tree_offset = Some(tree_offset);
        }
        self.nodes
            .try_reserve(node_count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(node_count, NodePose::default());
        self.nodes[node_index].colour_rate = rgba;
        self.nodes[node_index].colour_rate_written = true;
        Ok(())
    }

    pub fn set_node_scales<I>(
        &mut self,
        tree_offset: usize,
        count: usize,
        values: I,
    ) -> io::Result<()>
    where
        I: IntoIterator<Item = (u32, [f32; 3])>,
    {
        if !self.applies_to(tree_offset) {
            return Err(invalid("scale belongs to another FSS tree"));
        }
        if self.tree_offset.is_none() {
            self.tree_offset = Some(tree_offset);
        }
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(count, NodePose::default());
        for (node, value) in values {
            let node = usize::try_from(node).map_err(io::Error::other)?;
            let target = self
                .nodes
                .get_mut(node)
                .ok_or_else(|| invalid(format!("pose scale node {node} outside {count}")))?;
            target.scale = Some(value);
        }
        Ok(())
    }

    /// Each object's visibility is multiplied by its parent's inherited value
    /// only when flag bit 0x200 is set. Tree creation copies the FSS record's
    /// `+0x14` flags into the object; the runtime root's visibility starts at
    /// one.
    pub(crate) fn inherited_visibilities(&self, tree: &ssf::Tree<'_>) -> io::Result<Vec<f32>> {
        let hierarchy = tree.hierarchy()?;
        let mut parents = hierarchy.parents;
        let linked = self.nodes.iter().any(|node| node.link_parent.is_some());
        if linked {
            for (node, value) in self.nodes.iter().enumerate() {
                if let Some(parent) = value.link_parent {
                    if node >= parents.len() || parent >= parents.len() {
                        return Err(invalid("linked visibility parent outside FSS tree"));
                    }
                    parents[node] = Some(parent);
                }
            }
        }
        let order = if linked {
            linked_hierarchy_order(&parents)?
        } else {
            hierarchy.order
        };
        let mut values = vec![1.0; tree.nodes.len()];
        for index in order {
            let node = &tree.nodes[index];
            let local = match self.node(index).visibility {
                Some(value) => value,
                None => stored_visibility(node)?,
            };
            values[index] = if node.authored_render_flags()? & 0x200 != 0 {
                local * parents[index].map_or(1.0, |parent| values[parent])
            } else {
                local
            };
        }
        Ok(values)
    }

    pub fn set_node_visibilities<I>(&mut self, count: usize, values: I) -> io::Result<()>
    where
        I: IntoIterator<Item = (u32, f32)>,
    {
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(count, NodePose::default());
        for (node, value) in values {
            let node = usize::try_from(node).map_err(io::Error::other)?;
            let target = self
                .nodes
                .get_mut(node)
                .ok_or_else(|| invalid(format!("pose visibility node {node} outside {count}")))?;
            target.visibility = Some(value);
            target.visibility_gate_enabled = true;
        }
        Ok(())
    }

    /// Ungated objects a forced visibility wrote: the visibility their gated
    /// children inherit and the sticky bit 0x40. The gate stays as authored.
    pub fn set_forced_visibilities<I>(&mut self, count: usize, values: I) -> io::Result<()>
    where
        I: IntoIterator<Item = (u32, f32, bool)>,
    {
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(count, NodePose::default());
        for (node, value, hidden) in values {
            let node = usize::try_from(node).map_err(io::Error::other)?;
            let target = self
                .nodes
                .get_mut(node)
                .ok_or_else(|| invalid(format!("pose visibility node {node} outside {count}")))?;
            target.visibility = Some(value);
            target.hidden_6c_40 = hidden;
        }
        Ok(())
    }

    /// The background handler's named visibility requests on this tree, in
    /// request order. Each object a request reaches stores the value, unless
    /// this frame's sampled animation already writes its visibility. Its bit
    /// 0x40 then follows its inherited visibility from this frame's pose and
    /// the earlier requests, gated or not. A particle emitter passes the
    /// request to its engine; modifiers and type 0x17 objects take none.
    /// Returns whether any object was reached.
    pub fn apply_named_visibility<'r>(
        &mut self,
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        requests: impl IntoIterator<Item = &'r lycoris_engine::background::VisibilityRequest>,
    ) -> io::Result<bool> {
        if !self.applies_to(tree_offset) {
            return Err(invalid("named visibility belongs to another FSS tree"));
        }
        let count = tree.nodes.len();
        let mut parents = tree.hierarchy()?.parents;
        for (node, value) in self.nodes.iter().enumerate() {
            if let Some(parent) = value.link_parent {
                if node >= count || parent >= count {
                    return Err(invalid("linked visibility parent outside FSS tree"));
                }
                parents[node] = Some(parent);
            }
        }
        let animated: Vec<bool> = (0..count)
            .map(|index| self.node(index).visibility.is_some())
            .collect();
        // Every object's visibility as the inherited reads see it, updated as
        // each request writes.
        let mut current = Vec::new();
        current.try_reserve_exact(count).map_err(io::Error::other)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            current.push(match self.node(index).visibility {
                Some(value) => value,
                None => stored_visibility(node)?,
            });
        }
        let mut writes: Vec<(usize, f32, bool)> = Vec::new();
        let mut targets = Vec::new();
        for request in requests {
            for (index, node) in tree.nodes.iter().enumerate() {
                let name = node.name.unwrap_or_default();
                if !named_visibility_root(node) || !request.matches(name) {
                    continue;
                }
                targets.clear();
                if request.with_children && !tree.child_array(index).is_empty() {
                    named_visibility_subtree(tree, index, &mut targets)?;
                } else if takes_tree_visibility(node) {
                    targets.push(index);
                }
                for &target in &targets {
                    current[target] = request.value;
                    let hidden = inherited_visibility(tree, &parents, &current, target)?
                        < VISIBILITY_THRESHOLD;
                    writes.try_reserve(1).map_err(io::Error::other)?;
                    writes.push((target, request.value, hidden));
                }
            }
        }
        if writes.is_empty() {
            return Ok(false);
        }
        if self.tree_offset.is_none() {
            self.tree_offset = Some(tree_offset);
        }
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        if self.nodes.len() < count {
            self.nodes.resize(count, NodePose::default());
        }
        for (index, value, hidden) in writes {
            let node = &mut self.nodes[index];
            if !animated[index] {
                node.visibility = Some(value);
            }
            node.hidden_6c_40 = hidden;
        }
        Ok(true)
    }

    /// Multiply every node by an inherited programmable alpha layer.
    pub fn multiply_alpha(&mut self, count: usize, alpha: f32) -> io::Result<()> {
        if alpha == 1.0 {
            return Ok(());
        }
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        self.nodes.resize(count, NodePose::default());
        for node in &mut self.nodes {
            node.colour_rate[3] *= alpha;
            node.colour_rate_written = true;
        }
        Ok(())
    }

    pub fn multiply_node_alphas(
        &mut self,
        count: usize,
        alphas: &[(usize, f32)],
    ) -> io::Result<()> {
        let effective: Vec<(usize, f32)> = alphas
            .iter()
            .copied()
            .filter(|(_, alpha)| *alpha != 1.0)
            .collect();
        if effective.is_empty() {
            return Ok(());
        }
        if let Some((index, _)) = effective.iter().find(|(index, _)| *index >= count) {
            return Err(invalid(format!(
                "pose alpha node {index} outside the tree's {count} nodes"
            )));
        }
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        if self.nodes.len() < count {
            self.nodes.resize(count, NodePose::default());
        }
        for (index, alpha) in effective {
            let node = self
                .nodes
                .get_mut(index)
                .ok_or_else(|| invalid("pose alpha slot vanished"))?;
            node.colour_rate[3] *= alpha;
            node.colour_rate_written = true;
        }
        Ok(())
    }

    /// The background auto-rate manager's per-object rows: colour lanes
    /// multiply the renderer quad as [`Self::multiply_node_alphas`] does;
    /// visibility and scale replace the object's visibility and local scale as
    /// the visibility and scale animations write them.
    pub fn apply_background_object_rates(
        &mut self,
        count: usize,
        rows: &[lycoris_engine::world::map_display::ObjectRate],
    ) -> io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if let Some(row) = rows.iter().find(|row| row.node >= count) {
            return Err(invalid(format!(
                "pose object rate node {} outside the tree's {count} nodes",
                row.node
            )));
        }
        self.nodes
            .try_reserve(count.saturating_sub(self.nodes.len()))
            .map_err(io::Error::other)?;
        if self.nodes.len() < count {
            self.nodes.resize(count, NodePose::default());
        }
        for row in rows {
            let node = self
                .nodes
                .get_mut(row.node)
                .ok_or_else(|| invalid("pose object rate slot vanished"))?;
            if row.colour != [1.0; 3] {
                for (lane, value) in node.colour_rate.iter_mut().zip(row.colour) {
                    *lane *= value;
                }
                node.colour_rate_written = true;
            }
            if let Some(value) = row.visibility {
                node.visibility = Some(value);
                node.visibility_gate_enabled = true;
            }
            if let Some(value) = row.scale {
                node.scale = Some(value);
                node.scale_axis = [None; 3];
            }
        }
        Ok(())
    }

    /// The stored pose: no animation sampled, every node authored.
    pub fn stored() -> Self {
        Self::default()
    }

    pub fn is_stored(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn from_set_positions(
        tree_offset: usize,
        positions: &[(usize, [f32; 3])],
    ) -> io::Result<Self> {
        let mut pose = Self {
            tree_offset: Some(tree_offset),
            ..Self::default()
        };
        let highest = positions
            .iter()
            .map(|(node, _)| *node)
            .max()
            .map_or(0, |node| node.saturating_add(1));
        pose.nodes
            .try_reserve_exact(highest)
            .map_err(io::Error::other)?;
        pose.nodes.resize(highest, NodePose::default());
        for (node, position) in positions {
            let slot = pose
                .nodes
                .get_mut(*node)
                .ok_or_else(|| io::Error::other("SetPosition names a node outside the pose"))?;
            slot.position = Some(*position);
        }
        Ok(pose)
    }

    pub fn frame(&self) -> f32 {
        self.frame
    }

    pub fn bindings(&self) -> &[TrackBinding] {
        &self.bindings
    }

    pub(crate) fn set_dynamics_matrix(
        &mut self,
        node: usize,
        matrix: lycoris_assets::transform::NodeMatrices,
    ) -> io::Result<()> {
        self.dynamics
            .try_reserve(node.saturating_add(1).saturating_sub(self.dynamics.len()))
            .map_err(io::Error::other)?;
        self.dynamics.resize(node.saturating_add(1), None);
        let slot = self
            .dynamics
            .get_mut(node)
            .ok_or_else(|| io::Error::other("dynamics matrix node outside pose"))?;
        *slot = Some(matrix);
        Ok(())
    }

    /// Tracks whose name matched no node. The engine drops these: see
    /// [`TrackBinding`].
    pub fn unbound_tracks(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.node.is_none())
            .count()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn morph_writes(&self) -> &[MorphWrite] {
        &self.morph
    }

    pub fn push_waves(
        &mut self,
        waves: &[lycoris_engine::wave_modifier::WavePresentation],
    ) -> io::Result<()> {
        self.waves
            .try_reserve(waves.len())
            .map_err(io::Error::other)?;
        self.waves.extend_from_slice(waves);
        Ok(())
    }

    pub fn wave_writes(&self) -> &[lycoris_engine::wave_modifier::WavePresentation] {
        &self.waves
    }

    pub fn texture_writes(&self) -> &[TextureWrite] {
        &self.texture
    }

    pub fn palette_writes(&self) -> &[PaletteWrite] {
        &self.palette
    }

    /// Inspection-only capture control: draw an already sampled pose with its
    /// authored static palette. Production publication never calls this.
    pub fn clear_palette_writes_for_inspection(&mut self) {
        self.palette.clear();
    }

    pub fn push_texture_write(&mut self, write: TextureWrite) -> io::Result<()> {
        self.texture.try_reserve(1).map_err(io::Error::other)?;
        self.texture.push(write);
        Ok(())
    }

    pub fn material_identity(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for write in &self.texture {
            for word in [
                write.node as u32,
                write.name[0],
                write.name[1],
                write.type_id as u32,
                u32::from(write.axis),
                write.value.to_bits(),
            ] {
                for byte in word.to_le_bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        for write in &self.palette {
            for word in [
                write.track as u32,
                write.channel as u32,
                write.node as u32,
                write.name[0],
                write.name[1],
                write.variant as u32,
                write.value.to_bits(),
            ] {
                for byte in word.to_le_bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        hash
    }

    pub fn push_morph(&mut self, write: MorphWrite) -> io::Result<()> {
        self.morph.try_reserve(1).map_err(io::Error::other)?;
        self.morph.push(write);
        Ok(())
    }

    /// The requested weight for one morph target of one node, last write wins —
    /// each handler writes immediately, so the last channel of the frame is
    /// what the modifier holds.
    pub fn morph_weight(&self, node: usize, target_id: u32) -> Option<f32> {
        self.morph
            .iter()
            .rev()
            .find(|write| write.node == node && write.target_id == target_id)
            .map(|write| write.weight)
    }

    pub fn diagnostics(&self) -> &[PoseDiagnostic] {
        &self.diagnostics
    }

    /// Channels `lycoris_assets::animation` refused to sample. A refusal is a
    /// named engine behaviour this workspace does not reproduce, never a parse
    /// failure; the rest of the pose still applies.
    pub fn refusals(&self) -> usize {
        self.refusals
    }

    /// The pose for one node, or the identity when the animation does not reach
    /// it.
    pub fn node(&self, index: usize) -> NodePose {
        self.nodes.get(index).copied().unwrap_or_default()
    }

    /// Whether this pose was resolved against the tree at `tree_offset`.
    pub fn applies_to(&self, tree_offset: usize) -> bool {
        match self.tree_offset {
            None => true,
            Some(offset) => offset == tree_offset,
        }
    }

    pub fn sample(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        include_script_only: bool,
    ) -> io::Result<Self> {
        Self::sample_for_target(
            tree,
            tree_offset,
            animation,
            frame,
            include_script_only,
            false,
        )
    }

    pub fn sample_actor(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        include_script_only: bool,
    ) -> io::Result<Self> {
        Self::sample_for_target(
            tree,
            tree_offset,
            animation,
            frame,
            include_script_only,
            true,
        )
    }

    fn sample_for_target(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        include_script_only: bool,
        actor: bool,
    ) -> io::Result<Self> {
        let mut pose = Pose::prepare(animation)?;
        let mut scratch = Scratch::new();
        scratch.prepare(animation)?;
        animation::sample_into(
            animation,
            frame,
            include_script_only,
            &mut pose,
            &mut scratch,
        )?;
        Self::apply_for_target(
            tree,
            tree_offset,
            animation,
            frame,
            &pose,
            include_script_only,
            actor,
        )
    }

    /// The half of [`ScenePose::sample`] that needs no sampler: resolve an
    /// already-sampled [`Pose`] onto `tree`.
    pub fn apply(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        sampled: &Pose,
        include_script_only: bool,
    ) -> io::Result<Self> {
        Self::apply_for_target(
            tree,
            tree_offset,
            animation,
            frame,
            sampled,
            include_script_only,
            false,
        )
    }

    /// Apply hierarchy position stores before the FAS controllers.
    /// A position-axis channel keeps the unselected stored lanes; a whole
    /// position channel replaces the store, exactly as a later value store.
    pub fn apply_with_set_positions(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        sampled: &Pose,
        include_script_only: bool,
        positions: &[(usize, [f32; 3])],
    ) -> io::Result<Self> {
        Self::apply_for_target_and_positions(
            tree,
            tree_offset,
            animation,
            frame,
            sampled,
            include_script_only,
            false,
            positions,
        )
    }

    /// Apply a sampled character pose with the same motion-proxy destination
    /// rule as [`Self::sample_actor`]. The sampled lanes remain untouched.
    pub fn apply_actor(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        sampled: &Pose,
        include_script_only: bool,
    ) -> io::Result<Self> {
        Self::apply_for_target(
            tree,
            tree_offset,
            animation,
            frame,
            sampled,
            include_script_only,
            true,
        )
    }

    fn apply_for_target(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        sampled: &Pose,
        include_script_only: bool,
        actor: bool,
    ) -> io::Result<Self> {
        Self::apply_for_target_and_positions(
            tree,
            tree_offset,
            animation,
            frame,
            sampled,
            include_script_only,
            actor,
            &[],
        )
    }

    fn apply_for_target_and_positions(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        animation: &Animation<'_>,
        frame: f32,
        sampled: &Pose,
        include_script_only: bool,
        actor: bool,
        positions: &[(usize, [f32; 3])],
    ) -> io::Result<Self> {
        let bindings = bind_tracks_cached(tree, animation, 0)?;
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(tree.nodes.len())
            .map_err(io::Error::other)?;
        nodes.resize(tree.nodes.len(), NodePose::default());
        for &(index, position) in positions {
            let node = nodes
                .get_mut(index)
                .ok_or_else(|| invalid("SetPosition names a node outside the FAS tree"))?;
            node.position = Some(position);
        }
        let mut this = Self {
            shadow_publication: None,
            background_runtime_root: None,
            tree_offset: Some(tree_offset),
            nodes,
            dynamics: Vec::new(),
            bindings: bindings.tracks,
            cursor: bindings.cursor,
            morph: Vec::new(),
            waves: Vec::new(),
            texture: Vec::new(),
            palette: Vec::new(),
            diagnostics: Vec::new(),
            frame,
            refusals: sampled.refusals().len(),
        };
        for refused in sampled.refusals() {
            this.note(
                Some(refused.track),
                Some(refused.channel),
                Some(refused.type_id),
                refused.reason.message().to_owned(),
            )?;
        }

        for (track_index, track) in animation.tracks.iter().enumerate() {
            if track.script_only() && !include_script_only {
                continue;
            }
            let binding = this
                .bindings
                .get(track_index)
                .copied()
                .ok_or_else(|| invalid("track binding missing"))?;
            let Some(node_index) = binding.node else {
                this.note(
                    Some(track_index),
                    None,
                    None,
                    "no tree node carries this track's name; the engine builds no controller \
                     for it"
                        .to_owned(),
                )?;
                continue;
            };

            if actor && actor_motion_proxy_name(&track.name) {
                continue;
            }
            this.apply_track(track_index, track.channels.as_slice(), node_index, sampled)?;
        }

        for value in sampled.named_values() {
            let Some(node) = this
                .bindings
                .get(value.track)
                .and_then(|binding| binding.node)
            else {
                continue;
            };
            let Some(parent) = search_name_cached(tree, &value.name, name_hash(&value.name), 0)
            else {
                continue;
            };
            this.nodes[node].link_parent = Some(parent);
        }
        Ok(this)
    }

    fn note(
        &mut self,
        track: Option<usize>,
        channel: Option<usize>,
        type_id: Option<i16>,
        message: String,
    ) -> io::Result<()> {
        self.diagnostics.try_reserve(1).map_err(io::Error::other)?;
        self.diagnostics.push(PoseDiagnostic {
            track,
            channel,
            type_id,
            message,
        });
        Ok(())
    }

    fn apply_track(
        &mut self,
        track_index: usize,
        channels: &[Channel<'_>],
        node_index: usize,
        sampled: &Pose,
    ) -> io::Result<()> {
        // The transform half comes from the pose store's per-track slots, which
        // already hold the last write of each kind on this track.
        let position = sampled.position(track_index);
        let rotation = sampled.rotation(track_index);
        let scale = sampled.scale(track_index);
        let position_axis = sampled.position_axis(track_index);
        let rotation_axis = sampled.rotation_axis(track_index);
        if position.is_some() && position_axis.iter().any(Option::is_some) {
            self.note(
                Some(track_index),
                None,
                None,
                "this track drives both a whole position and a per-axis lane; the pose store \
                 keeps them apart (defect D007) and cannot say which channel wrote last, so the \
                 lane is applied over the whole position here"
                    .to_owned(),
            )?;
        }

        let axis_rotation = lycoris_assets::animation::rotation_axis_quaternion(rotation_axis)?;
        if axis_rotation.is_none() && rotation_axis.iter().any(Option::is_some) {
            self.note(
                Some(track_index),
                None,
                None,
                "this track's per-axis rotation lanes carry no axis-2 channel, so set value returns before max euler and the node keeps its authored quaternion"
                    .to_owned(),
            )?;
        }
        {
            let node = self
                .nodes
                .get_mut(node_index)
                .ok_or_else(|| invalid("posed node index out of range"))?;
            if position.is_some() {
                node.position = position;
            }
            if rotation.is_some() {
                node.rotation = rotation;
            }

            if axis_rotation.is_some() {
                node.rotation = axis_rotation;
            }
            if scale.is_some() {
                node.scale = scale;
            }
            for (lane, value) in position_axis.iter().enumerate() {
                if value.is_some()
                    && let Some(slot) = node.position_axis.get_mut(lane)
                {
                    *slot = *value;
                }
            }
        }
        // The render half: scalar and wide rows, merged back into this track's
        // own channel order so a later channel still overwrites an earlier one.
        let mut rows: Vec<(usize, i16, Row)> = Vec::new();
        rows.try_reserve(channels.len()).map_err(io::Error::other)?;
        for value in sampled.scalars() {
            if value.track == track_index {
                rows.push((value.channel, value.type_id, Row::Scalar(value.value)));
            }
        }
        for value in sampled.raw_values() {
            if value.track != track_index {
                continue;
            }
            match value.value {
                RawSample::Vector(vector) => {
                    rows.push((value.channel, value.type_id, Row::Vector(vector)));
                }
                // The compressed rotation classes' own handlers, 309 and 336;
                // see the module header. They join this track's channel order
                // so a later channel still wins the lane.
                RawSample::Quaternion(quaternion) => {
                    rows.push((value.channel, value.type_id, Row::Quaternion(quaternion)));
                }
            }
        }
        rows.sort_by_key(|(channel, _, _)| *channel);
        for (channel, type_id, row) in rows {
            self.apply_row(
                track_index,
                channel,
                type_id,
                row,
                node_index,
                channels.get(channel),
            )?;
        }
        Ok(())
    }

    fn apply_row(
        &mut self,
        track_index: usize,
        channel: usize,
        type_id: i16,
        row: Row,
        node_index: usize,
        record: Option<&Channel<'_>>,
    ) -> io::Result<()> {
        let mut unmapped = None;
        let mut no_op = None;
        let mut morph = None;
        let mut texture = None;
        let mut palette = None;
        {
            let node = self
                .nodes
                .get_mut(node_index)
                .ok_or_else(|| invalid("posed node index out of range"))?;
            match (type_id, row) {
                (7..=9, Row::Vector(value)) => {
                    node.scale = Some(value);
                    node.scale_axis = [None; 3];
                }
                (14 | 15, Row::Scalar(value)) => {
                    let lane =
                        usize::from(record.ok_or_else(|| invalid("scale axis record"))?.axis & 15);
                    *node
                        .scale_axis
                        .get_mut(lane)
                        .ok_or_else(|| invalid("scale axis outside triple"))? = Some(value);
                }
                // Value ids 218 and 220 set the wave filter's amplitudes.
                (218, Row::Vector(value)) => node.wave_filter.amplitudes = Some(value),
                (220, Row::Vector(value)) => node.wave_filter.angles = Some(value),
                // Value id 228 patches the packed inner colour's alpha.
                (228, Row::Scalar(value)) => node.wave_filter.inner_alpha = Some(value),
                // Value ids 234/236 store the block filter's two three-word
                // waves; id 244 patches the packed top alpha byte.
                (234, Row::Vector(value)) => node.block_filter.first_wave = Some(value),
                (236, Row::Vector(value)) => node.block_filter.second_wave = Some(value),
                (244, Row::Scalar(value)) => node.block_filter.alpha = Some(value),

                (22..=24, Row::Scalar(value)) => node.visibility = Some(value),

                (37..=39, Row::Vector(value)) => {
                    node.colour_rate[0] = value[0];
                    node.colour_rate[1] = value[1];
                    node.colour_rate[2] = value[2];
                    node.colour_rate_written = true;
                }
                // The same quad's w.
                (42..=44, Row::Scalar(value)) => {
                    node.colour_rate[3] = value;
                    node.colour_rate_written = true;
                }

                (68..=70, Row::Vector(value)) => {
                    node.rgba_colour = Some(value);
                    node.rgba_components[..3].fill(None);
                }
                (73..=75, Row::Scalar(value)) => {
                    node.rgba_alpha = Some(value);
                    node.rgba_components[3] = None;
                }

                (40 | 41, Row::Scalar(value)) => {
                    let axis = usize::from(
                        record
                            .ok_or_else(|| invalid("colour component record"))?
                            .axis
                            & 15,
                    );
                    *node
                        .colour_rate
                        .get_mut(axis)
                        .ok_or_else(|| invalid("colour component axis outside quad"))? = value;
                    node.colour_rate_written = true;
                }

                (71 | 72, Row::Scalar(value)) => {
                    let axis = usize::from(
                        record.ok_or_else(|| invalid("RGBA component record"))?.axis & 15,
                    );
                    *node
                        .rgba_components
                        .get_mut(axis)
                        .ok_or_else(|| invalid("RGBA component axis outside quad"))? = Some(value);
                }
                (16..=18, Row::Scalar(value)) => node.target_roll = Some(value),

                (65..=67, Row::Scalar(value)) => {
                    let axis =
                        usize::from(record.ok_or_else(|| invalid("UV modifier record"))?.axis & 15);
                    *node
                        .uv_modifier
                        .get_mut(axis)
                        .ok_or_else(|| invalid("UV modifier axis outside pair"))? = Some(value);
                }

                (309 | 336, Row::Quaternion(value)) => node.rotation = Some(value),

                (249..=260, Row::Scalar(value)) => {
                    let lane = usize::from(u16::try_from(type_id - 249).map_err(invalid)? / 3);
                    *node
                        .texture_shift
                        .get_mut(lane)
                        .ok_or_else(|| invalid("texture shift lane out of range"))? = Some(value);
                }

                (28 | 29, _) => no_op = Some(type_id),

                (62..=64, Row::Scalar(value)) => morph = Some(value),

                (30..=36, Row::Scalar(value)) => texture = Some(value),
                (76..=78, Row::Scalar(value)) => palette = Some(value),
                (id, _) => unmapped = Some(id),
            }
        }
        if let Some(value) = texture {
            let record = record.ok_or_else(|| invalid("texture controller record missing"))?;
            let reader = lycoris_formats::reader::Reader::new(&record.parameter);
            self.push_texture_write(TextureWrite {
                node: node_index,
                name: [
                    reader.u32(0).map_err(invalid)?,
                    reader.u32(4).map_err(invalid)?,
                ],
                type_id,
                axis: record.axis,
                value,
            })?;
        }
        if let Some(value) = palette {
            let record = record.ok_or_else(|| invalid("palette controller record missing"))?;
            let reader = lycoris_formats::reader::Reader::new(&record.parameter);
            let value = lycoris_assets::material_animation::material_write(
                type_id,
                record.axis,
                value,
                0,
                0,
                0,
                self.frame,
            )?
            .and_then(|write| match write {
                lycoris_assets::material_animation::MaterialWrite::MorphParameter(value) => {
                    Some(value)
                }
                _ => None,
            })
            .ok_or_else(|| invalid("palette controller conversion missing"))?;
            self.palette.try_reserve(1).map_err(io::Error::other)?;
            self.palette.push(PaletteWrite {
                track: track_index,
                channel,
                node: node_index,
                name: [
                    reader.u32(0).map_err(invalid)?,
                    reader.u32(4).map_err(invalid)?,
                ],
                variant: reader.u32(8).map_err(invalid)? as i32,
                value,
            });
        }
        if let Some(weight) = morph {
            match morph_target_id(record) {
                Some(target_id) => {
                    self.morph.try_reserve(1).map_err(io::Error::other)?;
                    self.morph.push(MorphWrite {
                        track: track_index,
                        channel,
                        node: node_index,
                        target_id,
                        weight,
                    });
                }
                None => self.note(
                    Some(track_index),
                    Some(channel),
                    Some(type_id),
                    format!(
                        "type id {type_id} samples {weight} but its parameter block is shorter than the morph-target word create controllers reads, so no morph animation is addressed"
                    ),
                )?,
            }
        }
        if let Some(id) = no_op {
            let extra = match record {
                Some(record) if record.is_section_marker() => {
                    " — slot 10, axis 0, so get controller interface(obj, 10, 0) reads it as a section marker"
                }
                _ => "",
            };
            self.note(
                Some(track_index),
                Some(channel),
                Some(id),
                format!(
                    "type id {id} resolves to the value handler's default branch for selector {id}, so the engine writes nothing for it{extra}"
                ),
            )?;
        }
        if let Some(id) = unmapped {
            let value = match row {
                Row::Scalar(value) => format!("{value}"),
                Row::Vector(value) => format!("{value:?}"),
                Row::Quaternion(value) => format!("{value:?}"),
            };
            let destination = match id {
                302 | 304 => "the checkpointed world-wind owner consumes this store (set value302/304); ScenePose carries no wind destination".to_owned(),
                48..=55 => "the live light manager owns this store (light animation handlers); ScenePose carries no light scalar destination".to_owned(),
                90..=96 | 98 | 111..=118 | 136 | 153..=188 | 265 | 267 => "the live particle owner consumes this emitter/pool store; ScenePose carries no particle scalar destination".to_owned(),
                _ => format!("its handler + 4*{id} is not transcribed, so nothing is written"),
            };
            self.note(
                Some(track_index),
                Some(channel),
                Some(id),
                format!("type id {id} samples {value}; {destination}"),
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
enum Row {
    Scalar(f32),
    Vector([f32; 3]),
    Quaternion([f32; 4]),
}

/// [`lycoris_assets::transform::evaluate_tree`] with `pose` applied to each
/// node's local channels first.
///
/// The pose is honoured only for the tree it was sampled against
/// ([`ScenePose::applies_to`]); any other tree composes from its authored
/// channels, which is what [`crate::scene::build_package_posed`] already does
/// for the paint list.
pub fn evaluate_tree_posed(
    tree: &ssf::Tree<'_>,
    tree_offset: usize,
    runtime_root: lycoris_assets::transform::NodeMatrices,
    mode: lycoris_assets::transform::ScaleFlagMode,
    max_nodes: usize,
    pose: &ScenePose,
) -> io::Result<Vec<Option<lycoris_assets::transform::NodeMatrices>>> {
    use lycoris_assets::transform;
    if !pose.applies_to(tree_offset) || pose.is_stored() {
        return transform::evaluate_tree(tree, runtime_root, mode, max_nodes);
    }
    if tree.nodes.len() > max_nodes {
        return Err(invalid("hierarchy node budget exceeded"));
    }
    let hierarchy = tree.hierarchy()?;
    let mut parents = hierarchy.parents.clone();
    let linked = pose.nodes.iter().any(|node| node.link_parent.is_some());
    if linked {
        for (node, value) in pose.nodes.iter().enumerate() {
            if let Some(parent) = value.link_parent {
                if node >= parents.len() || parent >= parents.len() {
                    return Err(invalid("linked hierarchy parent outside FSS tree"));
                }
                parents[node] = Some(parent);
            }
        }
    }
    // A link may point to a node later in FSS order. Reorder only when a
    // controller wrote one; ordinary hierarchies keep their existing order.
    let order = if linked {
        linked_hierarchy_order(&parents)?
    } else {
        hierarchy.order
    };
    let mut result: Vec<Option<transform::NodeMatrices>> = Vec::new();
    result
        .try_reserve_exact(tree.nodes.len())
        .map_err(io::Error::other)?;
    result.resize(tree.nodes.len(), None);
    for index in order {
        let node = tree
            .nodes
            .get(index)
            .ok_or_else(|| invalid("hierarchy order names no node"))?;
        if node.category() == 3 {
            *result
                .get_mut(index)
                .ok_or_else(|| invalid("hierarchy index out of range"))? =
                Some(pose.runtime_root_matrix(index, runtime_root)?);
            continue;
        }

        if let Some(matrix) = pose.dynamics.get(index).copied().flatten() {
            *result
                .get_mut(index)
                .ok_or_else(|| invalid("hierarchy index out of range"))? = Some(matrix);
            continue;
        }
        if !transform::composes_hierarchy_matrix(node.category(), node.node_type()) {
            continue;
        }
        let parent = match parents
            .get(index)
            .copied()
            .ok_or_else(|| invalid("hierarchy parent index out of range"))?
        {
            Some(parent) => Some(
                result
                    .get(parent)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| {
                        invalid(format!(
                            "node {index} has unresolved hierarchy parent {parent}"
                        ))
                    })?
                    .base,
            ),
            None => None,
        };
        let composed = transform::compose_node(
            transform::LodPlacement::of(tree, index)?.apply(node.local_transform()?, |local| {
                pose.node(index).local_transform(local)
            }),
            node.pivot_transform()?,
            parent.as_ref(),
            node.authored_render_flags()?,
            mode,
        )
        .map_err(|error| io::Error::new(error.kind(), format!("node {index}: {error}")))?;
        *result
            .get_mut(index)
            .ok_or_else(|| invalid("hierarchy index out of range"))? = Some(composed);
    }
    Ok(result)
}

fn linked_hierarchy_order(parents: &[Option<usize>]) -> io::Result<Vec<usize>> {
    // An iterative parent walk bounds stack use even at the 65,536-node FSS
    // parse ceiling. Nodes marked 1 belong to the current unresolved chain.
    let mut marks = vec![0u8; parents.len()];
    let mut order = Vec::new();
    let mut chain = Vec::new();
    order
        .try_reserve_exact(parents.len())
        .map_err(io::Error::other)?;
    chain
        .try_reserve_exact(parents.len())
        .map_err(io::Error::other)?;
    for start in 0..parents.len() {
        let mut node = start;
        loop {
            match marks[node] {
                2 => break,
                1 => return Err(invalid("hierarchy controller creates a hierarchy cycle")),
                _ => {}
            }
            marks[node] = 1;
            chain.push(node);
            let Some(parent) = parents[node] else { break };
            if parent >= parents.len() {
                return Err(invalid("linked parent outside FSS tree"));
            }
            node = parent;
        }
        while let Some(node) = chain.pop() {
            marks[node] = 2;
            order.push(node);
        }
    }
    Ok(order)
}

pub fn reflect_selected_records(
    segments: &[lycoris_formats::chain::Segment<'_>],
    attachment: lycoris_assets::assembly::AttachmentSource,
) -> io::Result<Vec<usize>> {
    use lycoris_formats::{physique, ssf};
    let fss = segments
        .get(attachment.tree_segment)
        .ok_or_else(|| invalid("reflect tree segment out of range"))?;
    let tree = ssf::parse(fss, 65536, 65536)?;
    let source = tree.spf_attachment_source(attachment.node)?;
    let hierarchy = tree.hierarchy()?;
    let mut selected = Vec::new();
    for (child, node) in tree.nodes.iter().enumerate() {
        if hierarchy.parents.get(child).copied().flatten() != Some(source)
            || !matches!(
                node.node_type(),
                physique::NODE_REFLECT | physique::NODE_REFRACT
            )
        {
            continue;
        }
        let segment_index = node
            .referenced_segment(segments)?
            .ok_or_else(|| invalid("reflect attachment not found"))?;
        let segment = segments
            .get(segment_index)
            .ok_or_else(|| invalid("reflect segment out of range"))?;
        let limits = physique::ModifierLimits::default();
        selected.extend(if node.node_type() == physique::NODE_REFLECT {
            physique::parse_reflect(segment, limits)?
                .selection
                .selected()?
        } else {
            physique::parse_refract(segment, limits)?
                .selection
                .selected()?
        });
    }
    selected.sort_unstable();
    selected.dedup();
    Ok(selected)
}

pub fn prepare_posed<'a>(
    segments: &[lycoris_formats::chain::Segment<'a>],
    root: lycoris_assets::transform::NodeMatrices,
    mode: lycoris_assets::transform::ScaleFlagMode,
    limits: lycoris_formats::model::Limits,
    pose: &ScenePose,
) -> io::Result<Vec<lycoris_assets::assembly::Instance<'a>>> {
    prepare_posed_staged(segments, root, mode, limits, pose, None, true)
}

/// [`prepare_posed`] with its **pose-independent stage retained** in `unpack`.
///
/// The two calls are the same function: only the VIF unpack of each attached
/// `FPS` comes from [`PackageUnpack`] instead of
/// [`lycoris_formats::model::prepare`], re-run only when the cache does not
/// hold it. Everything downstream is one body, so the two paths cannot produce
/// different geometry.
///
/// `unpack` must be the one belonging to *these* `segments`; it checks that
/// itself against the package identity it was last filled from and empties
/// itself when it disagrees, so a slot handed a different package re-unpacks
/// rather than serving another package's records.
pub fn prepare_posed_retained<'a>(
    segments: &[lycoris_formats::chain::Segment<'a>],
    root: lycoris_assets::transform::NodeMatrices,
    mode: lycoris_assets::transform::ScaleFlagMode,
    limits: lycoris_formats::model::Limits,
    pose: &ScenePose,
    unpack: &mut PackageUnpack,
) -> io::Result<Vec<lycoris_assets::assembly::Instance<'a>>> {
    prepare_posed_staged(segments, root, mode, limits, pose, Some(unpack), true)
}

/// Retain the original colour bytes for a renderer that applies programmable
/// colour rates during shading. This permits colour-only updates, including
/// a fade back from zero, without unpacking or transforming geometry again.
pub fn prepare_posed_geometry_retained<'a>(
    segments: &[lycoris_formats::chain::Segment<'a>],
    root: lycoris_assets::transform::NodeMatrices,
    mode: lycoris_assets::transform::ScaleFlagMode,
    limits: lycoris_formats::model::Limits,
    pose: &ScenePose,
    unpack: &mut PackageUnpack,
) -> io::Result<Vec<lycoris_assets::assembly::Instance<'a>>> {
    prepare_posed_staged(segments, root, mode, limits, pose, Some(unpack), false)
}

/// Keep stored vertex colours before the renderer's colour multiplier. Light
/// preparation combines that multiplier with the manager and caps alpha; the
/// subsequent VU shader multiplies each stored vertex exactly once.
pub fn prepare_posed_retained_for_lighting<'a>(
    segments: &[lycoris_formats::chain::Segment<'a>],
    root: lycoris_assets::transform::NodeMatrices,
    mode: lycoris_assets::transform::ScaleFlagMode,
    limits: lycoris_formats::model::Limits,
    pose: &ScenePose,
    unpack: &mut PackageUnpack,
) -> io::Result<Vec<lycoris_assets::assembly::Instance<'a>>> {
    prepare_posed_staged(segments, root, mode, limits, pose, Some(unpack), false)
}

#[allow(clippy::too_many_arguments)]
fn prepare_posed_staged<'a>(
    segments: &[lycoris_formats::chain::Segment<'a>],
    root: lycoris_assets::transform::NodeMatrices,
    mode: lycoris_assets::transform::ScaleFlagMode,
    mut limits: lycoris_formats::model::Limits,
    pose: &ScenePose,
    mut unpack: Option<&mut PackageUnpack>,
    apply_colours: bool,
) -> io::Result<Vec<lycoris_assets::assembly::Instance<'a>>> {
    use lycoris_assets::{assembly, skin};
    use lycoris_formats::{fps, model, physique};
    // A package with no FSS tree has no hierarchy to pose; its standalone FPS
    // geometry is `assembly::prepare`'s own fallback and is not restated here.
    if !segments.iter().any(|segment| segment.magic == *b"FSS\0") {
        return assembly::prepare(segments, root, mode, limits);
    }
    if let Some(cache) = &mut unpack {
        cache.begin(segments, mode, limits);
    }
    let mut probe = PoseProbe::new();
    let mut result = Vec::new();
    for (tree_segment, fss) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let mut mark = std::time::Instant::now();
        let tree = ssf::parse(fss, 65536, 65536)?;
        let hierarchy = tree.hierarchy()?;
        probe.add(0, &mut mark);
        let matrices = evaluate_tree_posed(&tree, fss.offset, root, mode, 65536, pose)?;
        let worlds: Vec<Option<skin::MatrixRows>> = matrices
            .iter()
            .map(|value| value.map(|matrix| matrix.world))
            .collect();
        probe.add(1, &mut mark);
        for (index, node) in tree.nodes.iter().enumerate() {
            if !node.is_mesh() {
                continue;
            }
            let source_index = tree.spf_attachment_source(index)?;
            let source_node = tree
                .nodes
                .get(source_index)
                .ok_or_else(|| invalid("FPS source node out of range"))?;
            let segment_index = source_node
                .referenced_segment(segments)?
                .ok_or_else(|| invalid("FPS attachment not found"))?;
            let segment = segments
                .get(segment_index)
                .ok_or_else(|| invalid("FPS attachment segment out of range"))?;
            if segment.magic != *b"FPS\0" {
                return Err(invalid("SPF attachment is not FPS"));
            }
            let world = worlds
                .get(index)
                .and_then(Option::as_ref)
                .ok_or_else(|| invalid("FPS world unresolved"))?;
            let source_world = worlds
                .get(source_index)
                .and_then(Option::as_ref)
                .ok_or_else(|| invalid("FPS source world unresolved"))?;
            // Stage one, the pose-independent half: the VIF unpack of this
            // attachment's `FPS`, its record and draw-binding tables and its
            // static vertex attributes. Nothing in it is a function of the
            // pose, the placement matrix or the scale-flag mode, so a caller
            // that retains one hands the same bytes back every tick.
            let mut prepared = match &mut unpack {
                Some(cache) => cache.prepared(
                    (tree_segment, segment_index),
                    segment,
                    fps::POSITION_DIVISOR,
                    fps::Record::polygon_vif_profile(),
                    limits,
                )?,
                None => model::prepare(
                    segment,
                    fps::POSITION_DIVISOR,
                    fps::Record::polygon_vif_profile(),
                    limits,
                )?,
            };
            probe.add(2, &mut mark);

            apply_morph_modifiers(
                &tree,
                &hierarchy,
                segments,
                source_index,
                pose,
                &mut prepared,
            )?;
            apply_wave_modifiers(
                &tree,
                &hierarchy,
                segments,
                fss.offset,
                source_index,
                pose,
                &mut prepared,
            )?;
            let modifier_pose = if pose.applies_to(fss.offset) {
                pose
            } else {
                &ScenePose::stored()
            };
            crate::uv_modifier::apply(
                &tree,
                &hierarchy,
                segments,
                source_index,
                modifier_pose,
                segment,
                &mut prepared,
            )?;
            if apply_colours && pose.applies_to(fss.offset) {
                apply_colour_rate(pose.node(index), &mut prepared)?;
            }
            let mut modifier = None;
            for (child, candidate) in tree.nodes.iter().enumerate() {
                if hierarchy.parents.get(child).copied().flatten() == Some(source_index)
                    && candidate.node_type() == 0x40
                {
                    if modifier.is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "multiple physique modifiers",
                        ));
                    }
                    modifier = Some(candidate);
                }
            }
            if let Some(modifier) = modifier {
                let target = modifier
                    .referenced_segment(segments)?
                    .ok_or_else(|| invalid("physique attachment not found"))?;
                let header = physique::parse_header(
                    segments
                        .get(target)
                        .ok_or_else(|| invalid("physique segment out of range"))?,
                    65536,
                    65536,
                )?;
                // The shared renderer's physique is evaluated in its owning
                // node's local frame. The finished local vertices are then
                // placed by this instance's own world below. Feeding the
                // instance world into the palette would cancel that placement
                // and collapse every clone back onto the source skeleton.
                let palette = skin::build_palette(&header, source_world, &worlds, 65536)?;
                probe.add(3, &mut mark);

                let attachment_key = (tree_segment, segment_index);
                let source = (segment.data.as_ptr() as usize, segment.data.len());
                let retain_record_skins = record_skin_cache_enabled() && unpack.is_some();
                let cached_record_skins = retain_record_skins
                    && unpack.as_deref().is_some_and(|cache| {
                        cache.has_record_skins(attachment_key, source, prepared.meshes.len())
                    });
                let records = if cached_record_skins {
                    None
                } else {
                    Some(fps::records(segment, 65536)?)
                };
                let blocks = header.influence_blocks(limits.vertices, 16 * 1024 * 1024)?;
                if blocks.len() != prepared.meshes.len() {
                    return Err(invalid("physique/FPS record count mismatch"));
                }
                let mut decoded_record_skins = if retain_record_skins && !cached_record_skins {
                    let mut decoded = Vec::new();
                    decoded
                        .try_reserve_exact(prepared.meshes.len())
                        .map_err(io::Error::other)?;
                    Some(decoded)
                } else {
                    None
                };
                let mut remaining = limits.vertices;
                for (record_index, (mesh, block)) in
                    prepared.meshes.iter_mut().zip(&blocks).enumerate()
                {
                    let count = mesh.geometry.positions.len();
                    let record_offset = mesh.geometry.record_offset;
                    let geometry = &mut mesh.geometry;
                    let (positions, normals) = (&mut geometry.positions, &mut geometry.normals);
                    if cached_record_skins {
                        let record_skin = unpack
                            .as_deref_mut()
                            .and_then(|cache| {
                                cache.record_skin(attachment_key, source, record_index)
                            })
                            .ok_or_else(|| invalid("retained record skin missing"))?;
                        probe.record_skin_hit();
                        if let Some(record_skin) = record_skin {
                            skin::deform_record_skin_in_place(
                                record_skin,
                                &palette,
                                positions,
                                normals.as_mut(),
                                remaining,
                            )?;
                        } else {
                            skin::deform_block_in_place(
                                block,
                                &palette,
                                positions,
                                normals.as_mut(),
                                remaining,
                            )?;
                        }
                    } else {
                        let record = records
                            .as_ref()
                            .and_then(|records| {
                                records.iter().find(|record| record.offset == record_offset)
                            })
                            .ok_or_else(|| invalid("prepared FPS record not found"))?;
                        let decode_mark = std::time::Instant::now();
                        let record_skin = record.record_skin(segment.data, count)?;
                        probe.record_skin_decoded(decode_mark);
                        if let Some(record_skin) = &record_skin {
                            skin::deform_record_skin_in_place(
                                record_skin,
                                &palette,
                                positions,
                                normals.as_mut(),
                                remaining,
                            )?;
                        } else {
                            skin::deform_block_in_place(
                                block,
                                &palette,
                                positions,
                                normals.as_mut(),
                                remaining,
                            )?;
                        }
                        if let Some(decoded) = &mut decoded_record_skins {
                            decoded.push(record_skin);
                        }
                    }
                    remaining = remaining
                        .checked_sub(count)
                        .ok_or_else(|| invalid("skinning vertex budget exceeded"))?;
                }
                if let (Some(cache), Some(decoded)) = (unpack.as_deref_mut(), decoded_record_skins)
                {
                    cache.retain_record_skins(attachment_key, source, decoded);
                }
                probe.add(4, &mut mark);
            }
            for mesh in &mut prepared.meshes {
                limits.vertices = limits
                    .vertices
                    .checked_sub(mesh.geometry.positions.len())
                    .ok_or_else(|| invalid("assembly vertex budget"))?;
                limits.triangles = limits
                    .triangles
                    .checked_sub(mesh.geometry.triangles.len())
                    .ok_or_else(|| invalid("assembly triangle budget"))?;
                for position in &mut mesh.geometry.positions {
                    *position = transform_point(world, *position, true);
                }
                if let Some(normals) = &mut mesh.geometry.normals {
                    for normal in normals {
                        *normal = transform_point(world, *normal, false);
                    }
                }
            }
            probe.add(5, &mut mark);
            result.try_reserve(1).map_err(io::Error::other)?;
            result.push(assembly::Instance {
                attachment: Some(assembly::AttachmentSource {
                    tree_segment,
                    node: index,
                }),
                segment_index,
                shadow_flags: node.shadow_flags()?,
                shadow_parameters: node.volume_shadow_parameters()?,
                prepared,
            });
        }
    }
    probe.report(result.len());
    Ok(result)
}

fn apply_colour_rate(
    posed: NodePose,
    prepared: &mut lycoris_formats::model::Prepared<'_>,
) -> io::Result<()> {
    if !posed.colour_rate_written {
        return Ok(());
    }
    let rate = posed.effective_colour_rate();
    for mesh in &mut prepared.meshes {
        if mesh.geometry.colours.is_none() {
            let mut colours = Vec::new();
            colours
                .try_reserve_exact(mesh.geometry.positions.len())
                .map_err(io::Error::other)?;
            colours.resize(mesh.geometry.positions.len(), [128; 4]);
            mesh.geometry.colours = Some(colours);
        }
        if let Some(colours) = &mut mesh.geometry.colours {
            for colour in colours {
                for (channel, value) in colour.iter_mut().enumerate() {
                    *value = (f32::from(*value) * rate[channel]).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    Ok(())
}

fn apply_morph_modifiers(
    tree: &ssf::Tree<'_>,
    hierarchy: &lycoris_formats::ssf::Hierarchy,
    segments: &[lycoris_formats::chain::Segment<'_>],
    node: usize,
    pose: &ScenePose,
    prepared: &mut lycoris_formats::model::Prepared<'_>,
) -> io::Result<()> {
    use lycoris_assets::morph::{apply_morph, clamp_weight, morph_is_inactive};
    use lycoris_formats::physique;
    for (child, candidate) in tree.nodes.iter().enumerate() {
        if hierarchy.parents.get(child).copied().flatten() != Some(node)
            || candidate.node_type() != physique::NODE_MORPH
        {
            continue;
        }
        let Some(target_segment) = candidate.referenced_segment(segments)? else {
            continue;
        };
        let segment = segments
            .get(target_segment)
            .ok_or_else(|| invalid("morph modifier segment out of range"))?;
        let limits = physique::ModifierLimits::default();
        let target = physique::parse_morph(segment, limits)?;

        let Some(requested) = pose.morph_weight(node, target.id) else {
            continue;
        };
        let weight = clamp_weight(requested, target.low, target.high);
        if morph_is_inactive(weight) {
            continue;
        }
        let covered = target.selection.selected()?;
        for (record, block) in covered.iter().zip(target.blocks(limits)?) {
            let Some(mesh) = prepared.meshes.get_mut(*record) else {
                continue;
            };
            let deltas = block.morph_deltas(limits.entries)?;
            let lycoris_formats::fps::Geometry {
                positions, normals, ..
            } = &mut mesh.geometry;
            match normals.as_mut() {
                Some(normals) => apply_morph(positions, normals, &deltas, weight),
                None => apply_morph(positions, &mut [], &deltas, weight),
            };
        }
    }
    Ok(())
}

/// The wave modifier replaces each vertex's y and normal from its cell; the
/// normal-wave modifier replaces the normal. Each record's cells come in record
/// order.
fn apply_wave_modifiers(
    tree: &ssf::Tree<'_>,
    hierarchy: &lycoris_formats::ssf::Hierarchy,
    segments: &[lycoris_formats::chain::Segment<'_>],
    tree_offset: usize,
    node: usize,
    pose: &ScenePose,
    prepared: &mut lycoris_formats::model::Prepared<'_>,
) -> io::Result<()> {
    use lycoris_engine::wave_modifier::WaveKind;
    use lycoris_formats::physique;
    if pose.waves.is_empty() {
        return Ok(());
    }
    for (child, candidate) in tree.nodes.iter().enumerate() {
        if hierarchy.parents.get(child).copied().flatten() != Some(node)
            || !matches!(
                candidate.node_type(),
                physique::NODE_WAVE | physique::NODE_NORMAL_WAVE
            )
        {
            continue;
        }
        let Some(grid) = pose.waves.iter().find(|wave| {
            wave.mesh.tree_offset == tree_offset
                && wave.mesh.node == node
                && wave.modifier_node == child
        }) else {
            continue;
        };
        let Some(target_segment) = candidate.referenced_segment(segments)? else {
            continue;
        };
        let segment = segments
            .get(target_segment)
            .ok_or_else(|| invalid("wave modifier segment out of range"))?;
        let wave = physique::parse_wave(segment, physique::ModifierLimits::default())?;
        let counts: Vec<usize> = prepared
            .meshes
            .iter()
            .map(|mesh| mesh.geometry.positions.len())
            .collect();
        for (mesh, cells) in prepared.meshes.iter_mut().zip(wave.record_cells(&counts)?) {
            let lycoris_formats::fps::Geometry {
                positions, normals, ..
            } = &mut mesh.geometry;
            for (index, cell) in cells.into_iter().enumerate() {
                let cell = usize::from(cell);
                let field = *grid
                    .field
                    .get(cell)
                    .ok_or_else(|| invalid("wave cell outside its published grid"))?;
                let normal = match grid.kind {
                    WaveKind::Height => {
                        positions[index][1] = field[0];
                        *grid
                            .normals
                            .get(cell)
                            .ok_or_else(|| invalid("wave normal outside its published grid"))?
                    }
                    WaveKind::Normal => field,
                };
                if let Some(normals) = normals.as_mut() {
                    normals[index] = [normal[0], normal[1], normal[2]];
                }
            }
        }
    }
    Ok(())
}

/// `LYCORIS_POSE_PROBE`: attribute one [`prepare_posed`] call to its six
/// phases, so the cost of the pose-dependent stage is measured rather than
/// guessed at. Off unless the variable is set, and then one line per call on
/// stderr — a measurement switch, like `LYCORIS_REWRITE_PROBE`, so a
/// before/after pair comes out of one build.
struct PoseProbe {
    on: bool,
    /// `tree`, `compose`, `unpack`, `palette`, `skin`, `world`.
    phases: [f64; 6],
    record_skin_hits: usize,
    record_skin_decodes: usize,
    record_skin_decode_ms: f64,
}

impl PoseProbe {
    fn new() -> Self {
        Self {
            on: std::env::var_os("LYCORIS_POSE_PROBE").is_some(),
            phases: [0.0; 6],
            record_skin_hits: 0,
            record_skin_decodes: 0,
            record_skin_decode_ms: 0.0,
        }
    }
    fn add(&mut self, phase: usize, mark: &mut std::time::Instant) {
        if !self.on {
            return;
        }
        let now = std::time::Instant::now();
        if let Some(slot) = self.phases.get_mut(phase) {
            *slot += (now - *mark).as_secs_f64() * 1000.0;
        }
        *mark = now;
    }
    fn record_skin_hit(&mut self) {
        if self.on {
            self.record_skin_hits += 1;
        }
    }
    fn record_skin_decoded(&mut self, mark: std::time::Instant) {
        if self.on {
            self.record_skin_decodes += 1;
            self.record_skin_decode_ms += mark.elapsed().as_secs_f64() * 1000.0;
        }
    }
    fn report(&self, instances: usize) {
        if !self.on {
            return;
        }
        eprintln!(
            "POSEPROBE instances {instances} tree {:.3} compose {:.3} unpack {:.3} palette {:.3} \
             skin {:.3} world {:.3} record_skin_hits {} record_skin_decodes {} \
             record_skin_decode {:.3}",
            self.phases[0],
            self.phases[1],
            self.phases[2],
            self.phases[3],
            self.phases[4],
            self.phases[5],
            self.record_skin_hits,
            self.record_skin_decodes,
            self.record_skin_decode_ms,
        );
    }
}

/// The default-on retained decode has a process-level diagnostic opt-out so
/// one release binary can measure both paths. Package data and palettes still
/// take their ordinary live paths in either mode.
fn record_skin_cache_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LYCORIS_DISABLE_RECORD_SKIN_CACHE").is_none())
}

// ------------------------------------------------- the retained unpack stage
//
// `model::prepare`'s VIF unpack is a byte-level interpreter over one `FPS`
// segment's packets, and it answers the *same* bytes on every tick: nothing it
// reads is a function of the pose, of the placement matrix or of the scale-flag
// mode, all of which reach the stage below it — `evaluate_tree_posed`, the
// physique palette, `skin::deform_meshes` and the per-vertex world transform.
// A per-tick content rewrite that re-ran it was decoding the same package again
// for every picture; this type is where the first stage's answer is kept.

/// What a retained unpack was filled from. Two calls with the same scope may
/// share entries; a call with any other scope empties the cache first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UnpackScope {
    /// The package chain: the address and length of the first segment's bytes
    /// and how many segments it holds. The caller pins the package bytes for as
    /// long as the retained content is uploaded (`ScenePass`'s `ContentKey`
    /// compares the same address), so this identifies the package.
    chain: (usize, usize, usize),
    /// The scale-flag mode. It reaches the *transform* stage and not the
    /// unpack, so it can never change an entry; it is part of the scope because
    /// the contract this cache is stated under names it, and carrying it costs
    /// one word.
    authored_scale_flags: bool,
    /// `Limits`, whose record ceiling bounds the record walk and whose vertex
    /// and triangle ceilings bound the decode.
    limits: (usize, usize, usize),
}

/// One package's retained pose-independent unpack, keyed by `(tree segment, attached segment)` and
/// bounded by a byte budget.
///
/// It lives beside the package's retained content (one per `PackageBuild`); copies made by
/// [`Self::share`] share the decoded records, which are released with the last copy. The budget
/// is the ceiling on what one package may hold before the cache goes back to unpacking per call.
///
/// It never serves a different package's records: every entry records the address and length of the
/// segment bytes it was unpacked from and is refused if the segment now offered is not the same
/// bytes, and the whole cache is emptied when the package chain, the scale-flag mode or the limits
/// move. A refused entry is re-unpacked, never approximated.
#[derive(Debug)]
pub struct PackageUnpack {
    scope: Option<UnpackScope>,
    entries: std::collections::BTreeMap<(usize, usize), UnpackEntry>,
    bytes: usize,
    budget: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
    record_skin_hits: u64,
    record_skin_decodes: u64,
}

#[derive(Debug)]
struct UnpackEntry {
    /// The segment bytes this was unpacked from, as `(address, length)`.
    source: (usize, usize),
    bytes: usize,
    /// Immutable once decoded, so copies of the cache share it.
    unpacked: std::sync::Arc<lycoris_formats::model::Unpacked>,
    /// One slot per record: the geometry that record was last handed out in,
    /// returned by [`PackageUnpack::recycle`]. Its positions and normals are
    /// last tick's posed ones and are overwritten; its triangles, UVs and
    /// stored colours are still this record's, because nothing between the
    /// hand-out and the return writes them — the pose stage skins and
    /// transforms positions and normals and reads everything else.
    pool: Vec<Option<lycoris_formats::fps::Geometry>>,
    /// The FPS record's trailing VU skin stream is immutable package data.
    /// `None` in the outer option means it has not been decoded; `None` in one
    /// record slot is the validated IDOM fallback for that record.
    record_skins: Option<std::sync::Arc<Vec<Option<lycoris_formats::fps::RecordSkin>>>>,
}

/// What one package's retained unpack may hold before it stops retaining.
///
/// A live character package's whole geometry is a small fraction of this; the
/// ceiling exists so a package this stage has never seen cannot grow the cache
/// without bound, and so that exceeding it is *reported* rather than silently
/// costing memory.
pub const DEFAULT_UNPACK_BUDGET: usize = 32 * 1024 * 1024;

impl Default for PackageUnpack {
    fn default() -> Self {
        Self::new(DEFAULT_UNPACK_BUDGET)
    }
}

impl PackageUnpack {
    #[must_use]
    pub fn new(budget: usize) -> Self {
        Self {
            scope: None,
            entries: std::collections::BTreeMap::new(),
            bytes: 0,
            budget,
            hits: 0,
            misses: 0,
            evictions: 0,
            record_skin_hits: 0,
            record_skin_decodes: 0,
        }
    }

    /// Hand one call's instances back so their geometry buffers are reused by the next.
    ///
    /// Each mesh goes back to the **record it came from** (keyed by its own segments and record
    /// index), so a returned buffer's triangles, UVs and stored colours are not copied again; its
    /// positions and normals are overwritten from the retained unpack, and a slot whose shape no
    /// longer matches is refilled whole.
    ///
    /// **Only hand back what this cache handed out**, unmodified except for the posed positions and
    /// normals; anything else would put another record's triangles into that record's slot.
    /// Instances with no attachment are dropped rather than filed.
    pub fn recycle(&mut self, instances: Vec<lycoris_assets::assembly::Instance<'_>>) {
        for instance in instances {
            let Some(attachment) = instance.attachment else {
                continue;
            };
            let key = (attachment.tree_segment, instance.segment_index);
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            for (index, mesh) in instance.prepared.meshes.into_iter().enumerate() {
                if let Some(slot) = entry.pool.get_mut(index) {
                    *slot = Some(mesh.geometry);
                }
            }
        }
    }

    /// Heap this cache retains, as [`lycoris_formats::model::Unpacked::retained_bytes`]
    /// accounts for it.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    /// Attachments served from the retained unpack, over this cache's life.
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits
    }
    /// Attachments that had to be unpacked, over this cache's life.
    #[must_use]
    pub fn misses(&self) -> u64 {
        self.misses
    }
    /// Times the cache was emptied: a package, mode or limit change, or the
    /// byte budget.
    #[must_use]
    pub fn evictions(&self) -> u64 {
        self.evictions
    }
    /// Record skin streams served from the retained immutable decode.
    #[must_use]
    pub fn record_skin_hits(&self) -> u64 {
        self.record_skin_hits
    }
    /// Record skin streams decoded from FPS bytes over this cache's life.
    #[must_use]
    pub fn record_skin_decodes(&self) -> u64 {
        self.record_skin_decodes
    }
    /// Retained entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.evictions = self.evictions.saturating_add(1);
        }
        self.entries.clear();
        self.bytes = 0;
    }

    /// A copy of this cache for another prepared content of the same package.
    ///
    /// The decoded records and record skins are shared, and every pooled
    /// geometry slot starts empty, so the copy's first use of a record copies
    /// it from the shared decode, which is what a first unpack hands out. The
    /// totals and counters are this cache's, so budget decisions in the copy
    /// are the ones this cache would make.
    pub fn share(&self) -> io::Result<Self> {
        let mut entries = std::collections::BTreeMap::new();
        for (key, entry) in &self.entries {
            let mut pool = Vec::new();
            pool.try_reserve_exact(entry.pool.len())
                .map_err(io::Error::other)?;
            pool.resize_with(entry.pool.len(), || None);
            entries.insert(
                *key,
                UnpackEntry {
                    source: entry.source,
                    bytes: entry.bytes,
                    unpacked: std::sync::Arc::clone(&entry.unpacked),
                    pool,
                    record_skins: entry.record_skins.clone(),
                },
            );
        }
        Ok(Self {
            scope: self.scope,
            entries,
            bytes: self.bytes,
            budget: self.budget,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            record_skin_hits: self.record_skin_hits,
            record_skin_decodes: self.record_skin_decodes,
        })
    }

    /// Scope this cache to one package, mode and limit set, emptying it when
    /// any of the three moved.
    fn begin(
        &mut self,
        segments: &[lycoris_formats::chain::Segment<'_>],
        mode: lycoris_assets::transform::ScaleFlagMode,
        limits: lycoris_formats::model::Limits,
    ) {
        let first = segments.first();
        let scope = UnpackScope {
            chain: (
                first.map_or(0, |segment| segment.data.as_ptr() as usize),
                first.map_or(0, |segment| segment.data.len()),
                segments.len(),
            ),
            authored_scale_flags: matches!(
                mode,
                lycoris_assets::transform::ScaleFlagMode::Authored
            ),
            limits: (limits.records, limits.vertices, limits.triangles),
        };
        if self.scope != Some(scope) {
            self.clear();
            self.scope = Some(scope);
        }
    }

    /// The prepared model for one attachment, from the retained unpack when it
    /// holds one and from a fresh [`lycoris_formats::model::unpack`] when it
    /// does not.
    fn prepared<'a>(
        &mut self,
        key: (usize, usize),
        segment: &lycoris_formats::chain::Segment<'a>,
        position_divisor: f32,
        incoming: lycoris_formats::vif::Registers,
        limits: lycoris_formats::model::Limits,
    ) -> io::Result<lycoris_formats::model::Prepared<'a>> {
        let source = (segment.data.as_ptr() as usize, segment.data.len());
        if let Some(entry) = self.entries.get_mut(&key)
            && entry.source == source
        {
            // The budget arithmetic `model::prepare` would have performed while
            // it decoded, performed on the retained totals: a retained unpack
            // is not a licence to exceed the caller's ceiling.
            entry.unpacked.fits(limits)?;
            self.hits = self.hits.saturating_add(1);
            return entry.unpacked.to_prepared_pooled(segment, &mut entry.pool);
        }
        self.misses = self.misses.saturating_add(1);
        let unpacked = lycoris_formats::model::unpack(segment, position_divisor, incoming, limits)?;
        let bytes = unpacked.retained_bytes();
        if let Some(stale) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(stale.bytes);
        }
        if self.bytes.saturating_add(bytes) > self.budget {
            self.clear();
        }
        if bytes > self.budget {
            // One attachment alone is over the ceiling: it is prepared and not
            // retained, so the cache never exceeds what it was given.
            return unpacked.into_prepared(segment);
        }
        let prepared = unpacked.to_prepared(segment)?;
        self.bytes = self.bytes.saturating_add(bytes);
        let mut pool = Vec::new();
        pool.try_reserve_exact(unpacked.records())
            .map_err(io::Error::other)?;
        pool.resize_with(unpacked.records(), || None);
        self.entries.insert(
            key,
            UnpackEntry {
                source,
                bytes,
                unpacked: std::sync::Arc::new(unpacked),
                pool,
                record_skins: None,
            },
        );
        Ok(prepared)
    }

    fn has_record_skins(
        &self,
        key: (usize, usize),
        source: (usize, usize),
        records: usize,
    ) -> bool {
        self.entries.get(&key).is_some_and(|entry| {
            entry.source == source
                && entry
                    .record_skins
                    .as_ref()
                    .is_some_and(|skins| skins.len() == records)
        })
    }

    fn record_skin(
        &mut self,
        key: (usize, usize),
        source: (usize, usize),
        record: usize,
    ) -> Option<&Option<lycoris_formats::fps::RecordSkin>> {
        let skin = self
            .entries
            .get(&key)
            .filter(|entry| entry.source == source)?
            .record_skins
            .as_ref()?
            .get(record)?;
        self.record_skin_hits = self.record_skin_hits.saturating_add(1);
        Some(skin)
    }

    fn retain_record_skins(
        &mut self,
        key: (usize, usize),
        source: (usize, usize),
        skins: Vec<Option<lycoris_formats::fps::RecordSkin>>,
    ) {
        self.record_skin_decodes = self
            .record_skin_decodes
            .saturating_add(u64::try_from(skins.len()).unwrap_or(u64::MAX));
        let Some(entry) = self.entries.get(&key) else {
            return;
        };
        if entry.source != source || entry.record_skins.is_some() || skins.len() != entry.pool.len()
        {
            return;
        }
        let retained = record_skins_retained_bytes(&skins, skins.capacity());
        if self.bytes.saturating_add(retained) > self.budget {
            return;
        }
        let Some(entry) = self.entries.get_mut(&key) else {
            return;
        };
        entry.bytes = entry.bytes.saturating_add(retained);
        entry.record_skins = Some(std::sync::Arc::new(skins));
        self.bytes = self.bytes.saturating_add(retained);
    }
}

fn record_skins_retained_bytes(
    skins: &[Option<lycoris_formats::fps::RecordSkin>],
    capacity: usize,
) -> usize {
    capacity
        .saturating_mul(std::mem::size_of::<Option<lycoris_formats::fps::RecordSkin>>())
        .saturating_add(skins.iter().flatten().fold(0usize, |bytes, skin| {
            bytes
                .saturating_add(
                    skin.slots
                        .capacity()
                        .saturating_mul(std::mem::size_of::<[usize; 2]>()),
                )
                .saturating_add(
                    skin.weights
                        .capacity()
                        .saturating_mul(std::mem::size_of::<[f32; 2]>()),
                )
        }))
}

/// `assembly::transform_vector`'s own arithmetic, in its own order.
fn transform_point(
    matrix: &lycoris_assets::skin::MatrixRows,
    vector: [f32; 3],
    position: bool,
) -> [f32; 3] {
    std::array::from_fn(|row| {
        let mut value = matrix[row][0] * vector[0];
        value += matrix[row][1] * vector[1];
        value += matrix[row][2] * vector[2];
        if position {
            value += matrix[row][3];
        }
        value
    })
}

pub fn search_name_cached(
    tree: &ssf::Tree<'_>,
    name: &[u8],
    hash: u32,
    cursor: usize,
) -> Option<usize> {
    let count = tree.nodes.len();
    if count == 0 {
        return None;
    }
    let mut at = cursor.min(count - 1);
    for _ in 0..count {
        let matched = tree.nodes.get(at).is_some_and(|node| {
            node.name.is_some_and(|candidate| {
                stored_hash(node) == Some(hash) && names_equal(name, candidate, NAME_BYTES)
            })
        });
        if matched {
            return Some(at);
        }
        at += 1;
        if at >= count {
            at = 0;
        }
    }
    None
}

impl ScenePose {
    /// Re-target this pose at `tree_offset` with `node_count` identity nodes,
    /// **keeping every buffer's capacity**.
    ///
    /// This is the reuse point: a picture worker holds one `ScenePose` per
    /// actor slot and restarts it each tick, so the only allocations are the
    /// ones the first few ticks perform while the buffers grow to the widest
    /// tree the session reaches.
    pub(crate) fn restart(
        &mut self,
        tree_offset: usize,
        node_count: usize,
        frame: f32,
    ) -> io::Result<()> {
        self.tree_offset = Some(tree_offset);
        self.background_runtime_root = None;
        self.nodes.clear();
        self.nodes
            .try_reserve(node_count)
            .map_err(io::Error::other)?;
        self.nodes.resize(node_count, NodePose::default());
        self.dynamics.clear();
        self.bindings.clear();
        self.waves.clear();
        self.morph.clear();
        self.texture.clear();
        self.palette.clear();
        self.diagnostics.clear();
        self.cursor = 0;
        self.frame = frame;
        self.refusals = 0;
        Ok(())
    }

    /// Rewind this pose to [`ScenePose::stored`] without releasing a buffer:
    /// no node row, no binding, and no tree it is scoped to. The reuse
    /// counterpart of `ScenePose::stored()` for an actor the animation stage
    /// sampled nothing for.
    pub(crate) fn restart_stored(&mut self) {
        self.waves.clear();
        self.tree_offset = None;
        self.background_runtime_root = None;
        self.nodes.clear();
        self.dynamics.clear();
        self.bindings.clear();
        self.morph.clear();
        self.texture.clear();
        self.palette.clear();
        self.diagnostics.clear();
        self.cursor = 0;
        self.frame = 0.0;
        self.refusals = 0;
    }

    /// Append one track's binding, in track order.
    pub(crate) fn bind(&mut self, binding: TrackBinding) -> io::Result<()> {
        self.bindings.try_reserve(1).map_err(io::Error::other)?;
        self.bindings.push(binding);
        Ok(())
    }

    pub(crate) fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor;
    }

    /// Channels the *session's* sampler refused, carried through unchanged.
    pub(crate) fn set_refusals(&mut self, refusals: usize) {
        self.refusals = refusals;
    }

    /// One node's pose, for a writer that resolved the binding itself.
    pub(crate) fn node_mut(&mut self, index: usize) -> Option<&mut NodePose> {
        self.nodes.get_mut(index)
    }

    /// How many nodes this pose covers. Zero is [`ScenePose::stored`].
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Paint identity including inherited-visibility branch outcomes. The
    /// source tree is fixed by the package cache key; binary writes already
    /// have distinct local identities, so only fractional visibility or
    /// runtime parent links require the extra hierarchy walk.
    pub fn paint_identity_with_visibility(
        &self,
        segments: &[lycoris_formats::chain::Segment<'_>],
    ) -> io::Result<u64> {
        let mut hash = self.paint_identity();
        if !self.nodes.iter().any(|node| {
            node.link_parent.is_some()
                || node
                    .visibility
                    .is_some_and(|value| value != 0.0 && value != 1.0)
        }) {
            return Ok(hash);
        }
        for segment in segments
            .iter()
            .filter(|segment| segment.magic == *b"FSS\0" && self.applies_to(segment.offset))
        {
            let tree = ssf::parse(segment, 65536, 65536)?;
            for (node, visibility) in tree.nodes.iter().zip(self.inherited_visibilities(&tree)?) {
                if node.is_mesh() {
                    hash ^= u64::from(visibility < VISIBILITY_THRESHOLD);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        Ok(hash)
    }

    pub fn paint_identity(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut hash = OFFSET;
        let mut fold = |value: u32| {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(PRIME);
            }
        };
        fold(self.nodes.len() as u32);
        if !self.texture.is_empty() || !self.palette.is_empty() {
            let material = self.material_identity();
            fold(material as u32);
            fold((material >> 32) as u32);
        }
        for node in &self.nodes {
            if let Some(flags) = node.persistence_flags_59d {
                fold(0x5950_059d);
                fold(u32::from(flags));
            }
            if node.extra_alpha_applied {
                fold(0x414c_5048);
            }
            if node.visibility_gate_enabled {
                fold(0x20);
            }
            if node.hidden_6c_40 {
                fold(0x40);
            }
            match node.visibility {
                Some(value) => {
                    fold(if value < VISIBILITY_THRESHOLD { 2 } else { 1 });
                }
                None => fold(0),
            }

            fold(u32::from(node.extends_transparent()));
        }
        hash
    }
}

/// Tree creation sets visibility from the record for type 1, type 8 and the
/// shared 6/9 case; every other object starts at one.
fn stored_visibility(node: &ssf::Node<'_>) -> io::Result<f32> {
    if matches!((node.category(), node.node_type()), (0 | 2, 1 | 6 | 8 | 9)) {
        Ok(node.floats::<1>(0x20)?[0])
    } else {
        Ok(1.0)
    }
}

/// Modifier objects mark their handler entry and take no visibility call.
fn is_visibility_modifier(node: &ssf::Node<'_>) -> bool {
    matches!(node.category(), 0 | 2) && (0x40..=0x47).contains(&node.node_type())
}

/// An object the named request's own loop considers: not a modifier, not
/// type 0x17 and not category 1.
fn named_visibility_root(node: &ssf::Node<'_>) -> bool {
    !is_visibility_modifier(node) && node.node_type() != 0x17 && node.category() != 1
}

/// Whether the tree object itself stores the value: a particle emitter passes
/// it to its engine.
fn takes_tree_visibility(node: &ssf::Node<'_>) -> bool {
    !is_visibility_modifier(node) && !matches!(node.node_type(), 0x0a | 0x17)
}

/// The object, then its authored children depth first in child-array order,
/// once for every listing that reaches them. Objects that take no value are
/// still walked through.
fn named_visibility_subtree(
    tree: &ssf::Tree<'_>,
    root: usize,
    targets: &mut Vec<usize>,
) -> io::Result<()> {
    let count = tree.nodes.len();
    let mut on_path = Vec::new();
    on_path.try_reserve_exact(count).map_err(io::Error::other)?;
    on_path.resize(count, false);
    let mut path: Vec<usize> = Vec::new();
    let mut stack = vec![(root, 0usize)];
    let mut visits = 0usize;
    while let Some((index, depth)) = stack.pop() {
        if path.len() > depth {
            for left in path.drain(depth..) {
                on_path[left] = false;
            }
        }
        let node = tree
            .nodes
            .get(index)
            .ok_or_else(|| invalid("FSS child outside node array"))?;
        if on_path[index] {
            return Err(invalid("FSS child arrays form a cycle"));
        }
        visits += 1;
        if visits > count.saturating_mul(count) {
            return Err(invalid("FSS child arrays list too many paths"));
        }
        on_path[index] = true;
        path.try_reserve(1).map_err(io::Error::other)?;
        path.push(index);
        if takes_tree_visibility(node) {
            targets.try_reserve(1).map_err(io::Error::other)?;
            targets.push(index);
        }
        let listed = tree.child_array(index);
        stack.try_reserve(listed.len()).map_err(io::Error::other)?;
        stack.extend(listed.into_iter().rev().map(|child| (child, depth + 1)));
    }
    Ok(())
}

/// The object's visibility times its parent's inherited one while its inherit
/// bit 0x200 is set, multiplied from the top of the chain down.
fn inherited_visibility(
    tree: &ssf::Tree<'_>,
    parents: &[Option<usize>],
    current: &[f32],
    index: usize,
) -> io::Result<f32> {
    let mut chain = vec![index];
    let mut at = index;
    while tree.nodes[at].authored_render_flags()? & 0x200 != 0 {
        let Some(parent) = parents.get(at).copied().flatten() else {
            break;
        };
        if chain.len() > tree.nodes.len() {
            return Err(invalid("cycle in visibility parent chain"));
        }
        chain.push(parent);
        at = parent;
    }
    let mut nodes = chain.iter().rev();
    let top = *nodes
        .next()
        .ok_or_else(|| invalid("empty visibility chain"))?;
    let mut value = current[top];
    for &node in nodes {
        value = current[node] * value;
    }
    Ok(value)
}

fn morph_target_id(record: Option<&Channel<'_>>) -> Option<u32> {
    let bytes = record?.parameter.get(..4)?;
    let mut word = [0u8; 4];
    word.copy_from_slice(bytes);
    Some(u32::from_le_bytes(word))
}

#[cfg(test)]
#[path = "../tests/unit/pose/map_component_tests.rs"]
mod map_component_tests;
