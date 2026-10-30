use crate::pose::{
    MorphWrite, ScenePose, TrackBinding, actor_motion_proxy_name, name_hash, search_name_cached,
};
use lycoris_assets::transform::{NodeMatrices, quaternion_translation_rows};
use lycoris_engine::{
    animation_driver::{TRACK_NAME_BYTES, TrackPose},
    face::FacePresentation,
    head_look::{ChainJoint, HeadLookOutput, LookAttributes, MAX_JOINTS, eye::EYE_OBJECT_NAME},
    placement::{Placement, Posture},
    session::{ActorPosePresentation, HeadLookPresentation},
};
use lycoris_formats::ssf;
use std::io;

pub const LOOK_NODE_NAME: &[u8] = b"LOOK";

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

// ---------------------------------------------------------------------------
// The placement
// ---------------------------------------------------------------------------

pub fn posture_quaternion(posture: Posture) -> io::Result<[f32; 4]> {
    let quaternion =
        lycoris_engine::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll]);
    if !quaternion.iter().all(|value| value.is_finite()) {
        return Err(invalid("posture quaternion is not finite"));
    }
    Ok(quaternion)
}

pub fn posture_is_yaw_only(posture: Posture) -> bool {
    posture.pitch == 0.0 && posture.roll == 0.0
}

pub fn placement_matrix(placement: Placement) -> io::Result<NodeMatrices> {
    let position = placement.position.as_array();
    if !position.iter().all(|value| value.is_finite()) {
        return Err(invalid("published placement position is not finite"));
    }
    let rows = quaternion_translation_rows(posture_quaternion(placement.posture)?, position);
    if !rows.iter().flatten().all(|value| value.is_finite()) {
        return Err(invalid("composed placement matrix is not finite"));
    }
    let mut base = rows;
    base[3] = [0.0, 0.0, 0.0, 1.0];
    Ok(NodeMatrices { base, world: rows })
}

// ---------------------------------------------------------------------------
// The pose
// ---------------------------------------------------------------------------

/// How many unbound track names one [`PublishedPoseStats`] carries verbatim.
///
/// Fixed storage, so naming them costs no allocation on the tick path. A pose
/// with more unbound tracks than this still **counts** every one of them in
/// [`PublishedPoseStats::unbound`]; only the naming is bounded.
pub const UNBOUND_NAME_SAMPLE: usize = 32;

/// What one published pose did and could not do, as counters.
///
/// Every field is a number rather than a sentence because this runs once per
/// actor per tick; the caller renders it into a report line once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PublishedPoseStats {
    /// Tracks the session published.
    pub tracks: usize,
    /// Tracks that bound to a node.
    pub bound: usize,

    pub unbound: usize,
    /// Nodes the binding pass reached more than once, so a later track's lane
    /// overwrote an earlier one — the engine's own last-writer rule, counted
    /// so a report can say it happened.
    pub overwritten: usize,
    /// Per-axis **rotation** lanes (handler ids 12/13) the session published.
    pub rotation_axis_lanes: usize,

    pub rotation_axis_applied: usize,

    pub rotation_axis_unconverted: usize,
    /// Tracks carrying both a whole position and a per-axis position lane. The
    /// lane wins, as `pose.rs` states, and the case is counted.
    pub mixed_position_tracks: usize,

    pub uv_shift_lanes: usize,
    /// Tracks that carried at least one of those lanes.
    pub uv_shift_tracks: usize,

    pub eye_uv_nodes: usize,

    pub uv_modifier_lanes: usize,
    /// Tracks that carried at least one modifier lane.
    pub uv_modifier_tracks: usize,

    pub rgba_lanes: usize,
    /// Tracks that carried at least one of those lanes.
    pub rgba_tracks: usize,
    /// Morph weights the face runtime published that reached a bound node.
    pub morph_weights: usize,
    /// Head-look joints the chain solve turned this tick.
    pub head_look_joints: usize,

    pub head_look_without_look_node: usize,
    /// Channels the session's own sampler refused, carried through.
    pub refusals: usize,

    pub cursor: usize,
    /// The first [`UNBOUND_NAME_SAMPLE`] track names that bound to no node,
    /// verbatim sixteen bytes each. An unbound track is a lane the drawn node
    /// never receives, so the actor keeps that node's authored transform; a
    /// report that only counts them cannot say *which* part of the skeleton
    /// fell back to its rest pose, which is the whole question when an actor
    /// looks half-animated.
    pub unbound_names: [[u8; TRACK_NAME_BYTES]; UNBOUND_NAME_SAMPLE],
    /// How many of [`Self::unbound_names`] are filled.
    pub unbound_named: usize,
}

impl PublishedPoseStats {
    pub const fn unrouted_lanes() -> &'static str {
        "none"
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PublishedActor<'a> {
    pub pose: &'a ActorPosePresentation,

    pub head_look: Option<&'a HeadLookPresentation>,

    pub eye_uv: Option<&'a lycoris_engine::head_look::eye::EyeUvOutput>,

    pub face: Option<&'a FacePresentation>,
}

impl<'a> PublishedActor<'a> {
    /// The pose alone, for a caller with no head-look or face publication.
    pub fn from_pose(pose: &'a ActorPosePresentation) -> Self {
        Self {
            pose,
            head_look: None,
            eye_uv: None,
            face: None,
        }
    }
}

/// Fill `pose` from one published actor pose, reusing its buffers.
///
/// `tree` is the actor's package's `FSS\0` and `tree_offset` that segment's
/// package offset, which is what [`ScenePose::applies_to`] gates on. Nothing is
/// allocated once the buffers have grown to the widest tree seen.
pub fn write_published(
    pose: &mut ScenePose,
    tree: &ssf::Tree<'_>,
    tree_offset: usize,
    actor: &PublishedActor<'_>,
) -> io::Result<PublishedPoseStats> {
    let published = actor.pose;
    pose.restart(tree_offset, tree.nodes.len(), published.frame)?;
    pose.set_refusals(published.refusals);
    let mut stats = PublishedPoseStats {
        tracks: published.tracks.len(),
        refusals: published.refusals,
        ..PublishedPoseStats::default()
    };
    let mut cursor = 0usize;
    let mut touched_last: Option<usize> = None;
    for (index, track) in published.tracks.iter().enumerate() {
        let name = track.name();
        let node = search_name_cached(tree, name, name_hash(name), cursor);
        if let Some(node) = node {
            cursor = node;
        }
        pose.bind(TrackBinding { track: index, node })?;
        let Some(node_index) = node else {
            stats.unbound += 1;
            if let Some(slot) = stats.unbound_names.get_mut(stats.unbound_named) {
                *slot = track.name;
                stats.unbound_named += 1;
            }
            continue;
        };
        stats.bound += 1;
        if touched_last == Some(node_index) {
            stats.overwritten += 1;
        }
        touched_last = Some(node_index);

        if actor_motion_proxy_name(name) {
            continue;
        }
        let mut sampled = track.pose;
        if published.object_colours.is_some() {
            sampled.colour_rate_written = false;
        }
        apply_track(pose, node_index, &sampled, &mut stats)?;
        if published.link_parents.is_empty() {
            if let Some(name) = sampled.link_parent_name {
                // A manually supplied publication without model identity can
                // still use the current sampled row. Session publications use
                // the exact object identity below, avoiding duplicate names.
                if let Some(parent) = search_name_cached(tree, &name, name_hash(&name), 0) {
                    pose.node_mut(node_index)
                        .ok_or_else(|| invalid("linked pose node outside tree"))?
                        .link_parent = Some(parent);
                }
            }
        }
    }
    // A controller's skipped/absent channel leaves the native object alone.
    // Current sampled rows are write receipts, not a complete hierarchy pose.
    // Install the engine's retained local channels by exact FSS identity before
    // the later option/billboard/dynamics owners. This also survives a picture
    // worker skipping the sole Run on which an apply-once channel was written.
    for local in published.tracks.local_transforms() {
        if local.object.tree_offset != tree_offset {
            continue;
        }
        let source = tree
            .nodes
            .get(local.object.node)
            .ok_or_else(|| invalid("retained local-transform node outside tree"))?;
        let actual = source.name.unwrap_or(&[]);
        if !(0..TRACK_NAME_BYTES).all(|i| actual.get(i).copied().unwrap_or(0) == local.name[i]) {
            return Err(invalid("retained local-transform node identity mismatch"));
        }
        let node = pose
            .node_mut(local.object.node)
            .ok_or_else(|| invalid("retained local-transform pose node outside tree"))?;
        node.position = Some(local.position);
        node.rotation = Some(local.rotation);
        node.scale = Some(local.scale);
        node.position_axis = [None; 3];
        node.scale_axis = [None; 3];
    }

    // SetVisibility retains object+200. SetValues2201C8..D4 can skip its
    // apply-once channel while Renderer::Run219160 still reads that object.
    // Keep the authored gate policy: publishing a retained value does not
    // enable visibility gating on an object whose native gate is disabled.
    for row in published.tracks.object_visibilities() {
        if row.object.tree_offset != tree_offset {
            continue;
        }
        let source = tree
            .nodes
            .get(row.object.node)
            .ok_or_else(|| invalid("retained visibility node outside tree"))?;
        let actual = source.name.unwrap_or(&[]);
        if !(0..TRACK_NAME_BYTES).all(|i| actual.get(i).copied().unwrap_or(0) == row.name[i]) {
            return Err(invalid("retained visibility node identity mismatch"));
        }
        pose.node_mut(row.object.node)
            .ok_or_else(|| invalid("retained visibility pose node outside tree"))?
            .visibility = Some(row.value);
    }

    // A sparse/apply-once SAF sample can have no RGBA row while the native
    // IDOM object still owns its previous +40 colour multiplier. The retained
    // quad replaces the modifier multiplier; the normal vertex-colour and
    // renderer colour-rate multiplication below remains unchanged.
    for (index, row) in published.tracks.rgba_modifiers().iter().enumerate() {
        if row.mesh.tree_offset != tree_offset {
            continue;
        }
        let modifier = tree
            .nodes
            .get(row.modifier.node)
            .ok_or_else(|| invalid("retained RGBA modifier node outside tree"))?;
        let mesh = tree
            .nodes
            .get(row.mesh.node)
            .ok_or_else(|| invalid("retained RGBA mesh node outside tree"))?;
        if row.modifier.tree_offset != tree_offset
            || modifier.node_type() != lycoris_formats::physique::NODE_RGBA
            || modifier.parent()? != i32::try_from(row.mesh.node).map_err(io::Error::other)?
            || mesh.node_type() != 1
        {
            return Err(invalid("retained RGBA modifier/mesh identity mismatch"));
        }
        if published.tracks.rgba_modifiers()[..index]
            .iter()
            .any(|prior| prior.mesh == row.mesh)
        {
            return Err(invalid("retained RGBA modifier order ambiguous"));
        }
        let node = pose
            .node_mut(row.mesh.node)
            .ok_or_else(|| invalid("retained RGBA pose node outside tree"))?;
        node.rgba_components = row.value.map(Some);
    }

    for link in &published.link_parents {
        if link.object.tree_offset != tree_offset {
            continue;
        }
        let node_index = link.object.node;
        let source = tree
            .nodes
            .get(node_index)
            .ok_or_else(|| invalid("published link node outside tree"))?;
        let actual = source.name.unwrap_or(&[]);
        if !(0..TRACK_NAME_BYTES).all(|i| actual.get(i).copied().unwrap_or(0) == link.node_name[i])
        {
            return Err(invalid("published link node identity mismatch"));
        }
        for name in &link.candidates {
            if let Some(parent) = search_name_cached(tree, name, name_hash(name), 0) {
                pose.node_mut(node_index)
                    .ok_or_else(|| invalid("retained link node outside tree"))?
                    .link_parent = Some(parent);
            }
        }
    }
    // Native +0x214 survives a clip that has no id16..18 row. The session
    // publishes the selected model's exact FSS identity, so duplicate node
    // names cannot alias each other at this final consumer.
    for roll in &published.target_rolls {
        if roll.object.tree_offset != tree_offset {
            continue;
        }
        let node = tree
            .nodes
            .get(roll.object.node)
            .ok_or_else(|| invalid("retained target-roll node outside tree"))?;
        let name = node.name.unwrap_or(&[]);
        if !(0..TRACK_NAME_BYTES).all(|i| name.get(i).copied().unwrap_or(0) == roll.name[i]) {
            return Err(invalid("retained target-roll node identity mismatch"));
        }
        pose.node_mut(roll.object.node)
            .ok_or_else(|| invalid("retained target-roll pose node outside tree"))?
            .target_roll = Some(roll.value);
    }
    // These values belong to native renderer objects, not to the current
    // sampled track names. Other FSS segments consume their own rows.
    if let Some(colours) = &published.object_colours {
        for colour in colours
            .iter()
            .filter(|row| row.object.tree_offset == tree_offset)
        {
            let index = colour.object.node;
            let source = tree
                .nodes
                .get(index)
                .ok_or_else(|| invalid("published colour node outside tree"))?;
            let actual = source.name.unwrap_or(&[]);
            if !(0..TRACK_NAME_BYTES).all(|i| actual.get(i).copied().unwrap_or(0) == colour.name[i])
            {
                return Err(invalid("published colour node identity mismatch"));
            }
            let node = pose
                .node_mut(index)
                .ok_or_else(|| invalid("published colour pose node outside tree"))?;
            if colour.value_written {
                node.colour_rate = colour.value;
                node.colour_rate_written = true;
            }
            node.persistence_flags_59d = colour.persistence_flags_59d;
        }
    }
    pose.set_cursor(cursor);
    stats.cursor = cursor;

    for write in published.tracks.morph_writes() {
        let Some(node) = pose
            .bindings()
            .get(write.track)
            .and_then(|binding| binding.node)
        else {
            continue;
        };
        pose.push_morph(MorphWrite {
            track: write.track,
            channel: write.channel,
            node,
            target_id: write.target_id,
            weight: write.weight,
        })?;
        stats.morph_weights += 1;
    }

    if let Some(head_look) = actor.head_look {
        apply_head_look(pose, tree, head_look, &mut stats)?;
    }

    for billboard in &published.billboards {
        let node_index = usize::try_from(billboard.node)
            .map_err(|_| invalid("published billboard node index overflow"))?;
        let node = tree
            .nodes
            .get(node_index)
            .ok_or_else(|| invalid("published billboard node outside tree"))?;
        let actual = node.name.unwrap_or(&[]);
        let same_name = (0..TRACK_NAME_BYTES)
            .all(|index| actual.get(index).copied().unwrap_or(0) == billboard.name[index]);
        if !same_name {
            return Err(invalid("published billboard node identity mismatch"));
        }
        pose.node_mut(node_index)
            .ok_or_else(|| invalid("published billboard pose node outside tree"))?
            .rotation = Some(billboard.rotation);
    }

    if let Some(face) = actor.face {
        apply_face(pose, tree, face, &mut stats)?;
    }

    for output in &published.dynamics {
        let node_index = usize::try_from(output.node)
            .map_err(|_| invalid("published dynamics node index overflow"))?;
        let node = tree
            .nodes
            .get(node_index)
            .ok_or_else(|| invalid("published dynamics node outside tree"))?;
        let actual = node.name.unwrap_or(&[]);
        let same_name = (0..TRACK_NAME_BYTES).all(|index| {
            let left = actual.get(index).copied().unwrap_or(0);
            let right = output.name.get(index).copied().unwrap_or(0);
            left == right
        });
        if !same_name {
            return Err(invalid("published dynamics node identity mismatch"));
        }
        pose.set_dynamics_matrix(
            node_index,
            NodeMatrices {
                base: output.base,
                world: output.world,
            },
        )?;
    }
    if let Some(eye_uv) = actor.eye_uv
        && apply_eye_uv(pose, tree, tree_offset, eye_uv)?
    {
        stats.eye_uv_nodes += 1;
    }
    Ok(stats)
}

pub fn apply_eye_uv(
    pose: &mut ScenePose,
    tree: &ssf::Tree<'_>,
    tree_offset: usize,
    output: &lycoris_engine::head_look::eye::EyeUvOutput,
) -> io::Result<bool> {
    if output.object.tree_offset != tree_offset {
        return Ok(false);
    }
    let node = tree
        .nodes
        .get(output.object.node)
        .ok_or_else(|| invalid("bound eye polygon outside FSS tree"))?;
    let name = node.name.unwrap_or(&[]);
    let end = name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(name.len());
    if &name[..end] != EYE_OBJECT_NAME {
        return Err(invalid("bound eye polygon identity mismatch"));
    }
    pose.set_node_eye_uv(
        tree_offset,
        tree.nodes.len(),
        output.object.node,
        output.pair,
    )?;
    Ok(true)
}

fn apply_head_look(
    pose: &mut ScenePose,
    tree: &ssf::Tree<'_>,
    published: &HeadLookPresentation,
    stats: &mut PublishedPoseStats,
) -> io::Result<()> {
    use lycoris_engine::head_look::flags;

    if let Some(copied) = published.copied_chain {
        if copied.len == 0 {
            return Ok(());
        }
        let Some(look) = search_name_cached(tree, LOOK_NODE_NAME, name_hash(LOOK_NODE_NAME), 0)
        else {
            stats.head_look_without_look_node += 1;
            return Ok(());
        };
        let hierarchy = tree.hierarchy()?;
        let mut parent = hierarchy.parents.get(look).copied().flatten();
        for rotation in copied.rotations.iter().take(usize::from(copied.len)) {
            let Some(index) = parent else {
                return Err(invalid("clone LOOK chain shorter than copied master chain"));
            };
            pose.node_mut(index)
                .ok_or_else(|| invalid("clone LOOK node outside posed tree"))?
                .rotation = Some(*rotation);
            stats.head_look_joints += 1;
            parent = hierarchy.parents.get(index).copied().flatten();
        }
        return Ok(());
    }

    if published.flags & flags::IK_ENABLED == 0 {
        return Ok(());
    }
    let Some(chain_record) = published.chain else {
        return Ok(());
    };
    let attributes = LookAttributes {
        joints: chain_record.joints,
        weights: chain_record.weights,
        axis_z: chain_record.axis_z,

        limits: lycoris_engine::head_look::LookLimits {
            pitch_min: 0.0,
            pitch_max: 0.0,
            yaw: 0.0,
        },
    };
    if attributes.joints == 0 || published.current == [0.0, 0.0] {
        return Ok(());
    }
    let Some(look) = search_name_cached(tree, LOOK_NODE_NAME, name_hash(LOOK_NODE_NAME), 0) else {
        stats.head_look_without_look_node += 1;
        return Ok(());
    };
    let hierarchy = tree.hierarchy()?;
    let mut chain = [ChainJoint {
        node: 0,
        rotation: [0.0, 0.0, 0.0, 1.0],
    }; MAX_JOINTS];
    let mut length = 0usize;
    let mut index = hierarchy.parents.get(look).copied().flatten();
    while length < usize::from(attributes.joints) {
        let Some(node_index) = index else { break };
        let Some(node) = tree.nodes.get(node_index) else {
            break;
        };

        let rotation = pose
            .node(node_index)
            .rotation
            .unwrap_or(node.local_transform()?.rotation);
        if let Some(slot) = chain.get_mut(length) {
            *slot = ChainJoint {
                node: u32::try_from(node_index).map_err(|_| invalid("node index overflow"))?,
                rotation,
            };
        }
        length += 1;
        index = hierarchy.parents.get(node_index).copied().flatten();
    }
    let mut output = HeadLookOutput::new();
    lycoris_engine::head_look::solve_chain(
        published.current,
        &attributes,
        chain.get(..length).unwrap_or(&[]),
        &mut output,
    )
    .map_err(|error| invalid(&format!("head-look chain does not solve: {error}")))?;
    for joint in output.joints() {
        let node_index =
            usize::try_from(joint.node).map_err(|_| invalid("joint index overflow"))?;
        let Some(node) = pose.node_mut(node_index) else {
            continue;
        };

        node.rotation = Some(joint.rotation);
        stats.head_look_joints += 1;
    }
    Ok(())
}

fn apply_face(
    pose: &mut ScenePose,
    tree: &ssf::Tree<'_>,
    face: &FacePresentation,
    stats: &mut PublishedPoseStats,
) -> io::Result<()> {
    if face.weights.is_empty() {
        return Ok(());
    }
    let Some(node) = search_name_cached(tree, EYE_OBJECT_NAME, name_hash(EYE_OBJECT_NAME), 0)
    else {
        return Ok(());
    };
    for weight in &face.weights {
        pose.push_morph(MorphWrite {
            track: usize::MAX,
            channel: usize::from(weight.channel),
            node,
            target_id: weight.morph_id,
            weight: weight.weight,
        })?;
        stats.morph_weights += 1;
    }
    Ok(())
}

fn apply_track(
    pose: &mut ScenePose,
    node_index: usize,
    track: &TrackPose,
    stats: &mut PublishedPoseStats,
) -> io::Result<()> {
    let axis_rotations = track
        .rotation_axis
        .iter()
        .filter(|value| value.is_some())
        .count();
    stats.rotation_axis_lanes += axis_rotations;

    let axis_rotation = lycoris_assets::animation::rotation_axis_quaternion(track.rotation_axis)
        .map_err(|error| invalid(&format!("per-axis rotation does not compose: {error}")))?;
    if axis_rotation.is_some() {
        stats.rotation_axis_applied += 1;
    } else if axis_rotations != 0 {
        stats.rotation_axis_unconverted += 1;
    }
    if track.position.is_some() && track.position_axis.iter().any(Option::is_some) {
        stats.mixed_position_tracks += 1;
    }
    let node = pose
        .node_mut(node_index)
        .ok_or_else(|| invalid("published pose node index out of range"))?;
    if track.position.is_some() {
        node.position = track.position;
    }
    if track.rotation.is_some() {
        node.rotation = track.rotation;
    }

    if axis_rotation.is_some() {
        node.rotation = axis_rotation;
    }
    if track.scale.is_some() {
        node.scale = track.scale;
        node.scale_axis = [None; 3];
    }
    for (lane, value) in track.scale_axis.iter().enumerate() {
        if let Some(value) = value {
            node.scale_axis[lane] = Some(*value);
        }
    }
    for (lane, value) in track.position_axis.iter().enumerate() {
        if value.is_some()
            && let Some(slot) = node.position_axis.get_mut(lane)
        {
            *slot = *value;
        }
    }
    if track.target_roll.is_some() {
        node.target_roll = track.target_roll;
    }
    if track.visibility.is_some() {
        node.visibility = track.visibility;
    }
    // `colour_rate_written` is the session's own record of whether any handler
    // wrote the quad. An unwritten quad is the constructor's 1.0 and must stay
    // distinguishable from a rate that sampled to exactly one.
    if track.colour_rate_written {
        node.colour_rate = track.colour_rate;
        node.colour_rate_written = true;
    }

    let mut carried = false;
    for (lane, value) in track.uv_shift.iter().enumerate() {
        if value.is_some()
            && let Some(slot) = node.texture_shift.get_mut(lane)
        {
            *slot = *value;
            carried = true;
            stats.uv_shift_lanes += 1;
        }
    }
    if carried {
        stats.uv_shift_tracks += 1;
    }

    let mut modifier = false;
    for (lane, value) in track.uv_modifier.iter().enumerate() {
        if value.is_some()
            && let Some(slot) = node.uv_modifier.get_mut(lane)
        {
            *slot = *value;
            modifier = true;
            stats.uv_modifier_lanes += 1;
        }
    }
    if modifier {
        stats.uv_modifier_tracks += 1;
    }

    let mut tinted = false;
    for (lane, value) in track.rgba.iter().enumerate() {
        if value.is_some()
            && let Some(slot) = node.rgba_components.get_mut(lane)
        {
            *slot = *value;
            tinted = true;
            stats.rgba_lanes += 1;
        }
    }
    if tinted {
        stats.rgba_tracks += 1;
    }
    Ok(())
}

impl ScenePose {
    /// One published actor pose, resolved onto `tree`.
    ///
    /// The allocating entry point: it builds a fresh `ScenePose`. A per-tick
    /// caller uses [`PublishedPoses`], which reuses one per actor slot.
    pub fn from_published(
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        actor: &PublishedActor<'_>,
    ) -> io::Result<(Self, PublishedPoseStats)> {
        let mut pose = Self::stored();
        let stats = write_published(&mut pose, tree, tree_offset, actor)?;
        Ok((pose, stats))
    }
}

// ---------------------------------------------------------------------------
// The reusable set
// ---------------------------------------------------------------------------

/// One reusable `ScenePose` per actor slot of a picture.
///
/// This is the "reusable scratch owned by the caller" the per-tick bridge needs
/// so a picture allocates nothing: [`PublishedPoses::begin`] rewinds the set
/// without releasing a single buffer, and each `push_*` reuses the slot that
/// tick's predecessor left behind. The set lives inside the caller's own
/// frame-buffer set, so its capacity is bounded by the widest picture the
/// session ever published rather than by the run's length.
#[derive(Debug, Default, Clone)]
pub struct PublishedPoses {
    poses: Vec<ScenePose>,
    live: usize,
}

impl PublishedPoses {
    /// Rewind for a new picture, keeping every buffer.
    pub fn begin(&mut self) {
        self.live = 0;
    }

    /// Poses this picture holds.
    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Slots retained across pictures, which is the high-water mark of
    /// [`Self::len`]. Reporting only.
    pub fn retained(&self) -> usize {
        self.poses.len()
    }

    /// One picture's pose at `index`, or `None` past its end.
    pub fn get(&self, index: usize) -> Option<&ScenePose> {
        if index >= self.live {
            return None;
        }
        self.poses.get(index)
    }

    pub fn apply_shadow_publication(
        &mut self,
        index: usize,
        publication: &lycoris_engine::animation_shadow::ShadowPublication,
    ) -> io::Result<()> {
        if index >= self.live {
            return Err(invalid("shadow publication index outside live poses"));
        }
        self.poses
            .get_mut(index)
            .ok_or_else(|| invalid("shadow publication pose vanished"))?
            .set_shadow_publication(publication)
    }

    pub fn apply_alpha(&mut self, index: usize, nodes: usize, alpha: f32) -> io::Result<()> {
        if index >= self.live {
            return Err(invalid("pose alpha index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("pose alpha slot vanished"))?;
        pose.multiply_alpha(nodes, alpha)?;
        if alpha != 1.0 {
            for node in 0..nodes {
                if let Some(node) = pose.node_mut(node) {
                    node.extra_alpha_applied = true;
                }
            }
        }
        Ok(())
    }

    /// Apply each object's complete programmable alpha once. Named rows
    /// replace the inherited actor value for their object; callers supply the
    /// fallback for every other node in the selected FSS tree.
    pub fn apply_node_alphas(
        &mut self,
        index: usize,
        nodes: usize,
        alphas: &[(usize, f32)],
    ) -> io::Result<()> {
        if index >= self.live {
            return Err(invalid("pose alpha index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("pose alpha slot vanished"))?;
        pose.multiply_node_alphas(nodes, alphas)?;
        for &(node, alpha) in alphas {
            if alpha != 1.0 {
                pose.node_mut(node)
                    .ok_or_else(|| invalid("pose extra-alpha slot vanished"))?
                    .extra_alpha_applied = true;
            }
        }
        Ok(())
    }

    /// Apply retained Command32 Scale values to the live selected hierarchy.
    pub fn apply_node_scales<I>(
        &mut self,
        index: usize,
        tree_offset: usize,
        nodes: usize,
        values: I,
    ) -> io::Result<()>
    where
        I: IntoIterator<Item = (u32, [f32; 3])>,
    {
        if index >= self.live {
            return Err(invalid("pose scale index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("pose scale slot vanished"))?;
        pose.set_node_scales(tree_offset, nodes, values)
    }

    pub fn apply_visibility<I>(&mut self, index: usize, nodes: usize, values: I) -> io::Result<()>
    where
        I: IntoIterator<Item = (u32, f32)>,
    {
        if index >= self.live {
            return Err(invalid("pose visibility index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("pose visibility slot vanished"))?;
        pose.set_node_visibilities(nodes, values)
    }

    /// Ungated objects with CSsfHandler2::SetVisibility's sticky bit 0x40.
    pub fn apply_forced_visibility<I>(
        &mut self,
        index: usize,
        nodes: usize,
        values: I,
    ) -> io::Result<()>
    where
        I: IntoIterator<Item = (u32, f32, bool)>,
    {
        if index >= self.live {
            return Err(invalid("pose visibility index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("pose visibility slot vanished"))?;
        pose.set_forced_visibilities(nodes, values)
    }

    /// Apply retained IDOM kind-5 values after sparse SAF publication.
    pub fn apply_uv_modifiers(
        &mut self,
        index: usize,
        tree_offset: usize,
        nodes: usize,
        values: &[(usize, [f32; 2])],
    ) -> io::Result<()> {
        if index >= self.live {
            return Err(invalid("UV modifier pose index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("UV modifier pose slot vanished"))?;
        for &(node, lanes) in values {
            pose.set_node_uv_modifier(tree_offset, nodes, node, lanes)?;
        }
        Ok(())
    }

    pub fn apply_waves(
        &mut self,
        index: usize,
        waves: &[lycoris_engine::wave_modifier::WavePresentation],
    ) -> io::Result<()> {
        if index >= self.live {
            return Err(invalid("wave pose index outside live poses"));
        }
        self.poses
            .get_mut(index)
            .ok_or_else(|| invalid("wave pose slot vanished"))?
            .push_waves(waves)
    }

    fn next_slot(&mut self) -> io::Result<&mut ScenePose> {
        if self.live == self.poses.len() {
            self.poses.try_reserve(1).map_err(io::Error::other)?;
            self.poses.push(ScenePose::stored());
        }
        let slot = self.live;
        self.live += 1;
        self.poses
            .get_mut(slot)
            .ok_or_else(|| invalid("pose slot vanished"))
    }

    /// Append one published pose, reusing the slot's buffers.
    pub fn push_published(
        &mut self,
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        actor: &PublishedActor<'_>,
    ) -> io::Result<(usize, PublishedPoseStats)> {
        let index = self.live;
        let slot = self.next_slot()?;
        let stats = write_published(slot, tree, tree_offset, actor)?;
        Ok((index, stats))
    }

    pub fn apply_eye_uv(
        &mut self,
        index: usize,
        tree: &ssf::Tree<'_>,
        tree_offset: usize,
        output: &lycoris_engine::head_look::eye::EyeUvOutput,
    ) -> io::Result<bool> {
        if index >= self.live {
            return Err(invalid("eye UV pose index outside live poses"));
        }
        let pose = self
            .poses
            .get_mut(index)
            .ok_or_else(|| invalid("eye UV pose slot vanished"))?;
        apply_eye_uv(pose, tree, tree_offset, output)
    }

    pub fn push_stored(&mut self) -> io::Result<usize> {
        let index = self.live;
        let slot = self.next_slot()?;
        slot.restart_stored();
        Ok(index)
    }
}

#[cfg(test)]
#[path = "../tests/unit/published/scale_publication_tests.rs"]
mod scale_publication_tests;
