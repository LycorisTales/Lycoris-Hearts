use crate::pose::ScenePose;
use lycoris_assets::animation::{Pose, Scratch, sample_into_with};
use lycoris_formats::{chain, fas, ssf};
use std::io;

pub const HALTED_NAMES: [&str; 4] = ["AmbientColor", "FogColor", "FogNear", "FogFar"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapTrackClock {
    DayFrame,

    MapAnimation,

    Halted,
}

impl MapTrackClock {
    #[must_use]
    pub fn for_name(name: &str) -> Self {
        if name.starts_with(crate::lighting::DAY_FRAME_NAME_PREFIX) {
            return Self::DayFrame;
        }
        if crate::lighting::HALTED_NAME_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
            || HALTED_NAMES.contains(&name)
        {
            return Self::Halted;
        }
        Self::MapAnimation
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::DayFrame => "day-frame",
            Self::MapAnimation => "map-animation",
            Self::Halted => "halted",
        }
    }
}

/// One track of the map's animation, with the clock it was evaluated at.
#[derive(Debug, Clone, PartialEq)]
pub struct MapTrackRow {
    pub track: usize,
    pub name: String,
    pub clock: MapTrackClock,
    /// The frame the channels were sampled at; `None` for a halted track and
    /// for a map-animation track with no counter.
    pub frame: Option<f32>,
    /// The channel type ids the track carries, in file order.
    pub channel_types: Vec<i16>,

    pub node: Option<usize>,
}

/// One map's slot-4 animation, evaluated on both clocks and resolved onto the
/// slot-3 tree the picture draws.
#[derive(Debug, Clone)]
pub struct MapPose {
    /// The `FSS\0` segment the pose applies to — [`ScenePose::applies_to`]
    /// refuses it for any other tree of the same chain.
    pub tree_offset: usize,
    /// Ordinal of that tree among the chain's `FSS\0` segments.
    pub tree_index: usize,
    /// How many `FSS\0` trees the chain holds. A chain with more than one is
    /// reported rather than silently posing only the first.
    pub trees: usize,
    pub day_frame: f32,

    pub map_animation_frame: Option<f32>,
    pub pose: ScenePose,

    pub matrices: Vec<Option<lycoris_assets::transform::NodeMatrices>>,
    pub light_nodes: Vec<(usize, Option<String>)>,
    pub rows: Vec<MapTrackRow>,
}

impl MapPose {
    /// Report destinations of evaluated channels. A light/particle write is
    /// consumed by its dedicated manager, not by ScenePose's geometry lanes.
    /// Counts do not hide sampler refusals or unbound tracks.
    #[must_use]
    pub fn channel_destinations(&self) -> std::collections::BTreeMap<&'static str, usize> {
        let mut counts = std::collections::BTreeMap::new();
        for row in self.rows.iter().filter(|row| row.frame.is_some()) {
            for kind in &row.channel_types {
                let destination = if row.node.is_none() {
                    "unbound"
                } else {
                    match kind {
                        0..=18
                        | 22..=24
                        | 37..=44
                        | 62..=64
                        | 65..=67
                        | 68..=75
                        | 249..=260
                        | 309
                        | 336 => "scene",
                        30..=36 | 76..=78 => "texture",
                        48..=55 => "light",
                        90..=96 | 98 | 111..=118 | 136 | 153..=188 | 265 | 267 => "particle",
                        218 | 220 | 228 => "wave-filter",
                        234 | 236 | 244 => "block-filter",
                        302 | 304 => "world-wind",
                        28 | 29 => "engine-no-op",
                        _ => "unsupported",
                    }
                };
                *counts.entry(destination).or_insert(0) += 1;
            }
        }
        counts
    }

    /// Tracks the map's own counter drives, i.e. those a tick can move.
    #[must_use]
    pub fn animated_tracks(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.clock == MapTrackClock::MapAnimation && row.frame.is_some())
            .count()
    }

    #[must_use]
    pub fn halted_tracks(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.clock == MapTrackClock::Halted)
            .count()
    }

    /// One line for a capture or playback report.
    #[must_use]
    pub fn summary(&self) -> String {
        let moved = self
            .rows
            .iter()
            .filter(|row| row.frame.is_some() && row.node.is_some())
            .map(|row| format!("{}@{}", row.name, row.clock.name()))
            .collect::<Vec<_>>();
        format!(
            "map animation pose: day frame {}, map animation frame {}, {} track(s) evaluated, {} halted by setting map, {} tree(s) in the chain [{}]; channel destinations {:?}, {} sampler refusal(s)",
            self.day_frame,
            self.map_animation_frame
                .map_or_else(|| "none".to_owned(), |value| format!("{value}")),
            moved.len(),
            self.halted_tracks(),
            self.trees,
            moved.join(", "),
            self.channel_destinations(),
            self.pose.refusals(),
        )
    }
}

pub fn sample_map_pose(
    scene: &[u8],
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: fas::Limits,
    day_frame: f64,
    map_animation_frame: Option<f32>,
) -> io::Result<Option<MapPose>> {
    sample_map_pose_with_objects(
        scene,
        slot4,
        segment_limit,
        limits,
        day_frame,
        map_animation_frame,
        &[],
    )
}

pub fn sample_map_pose_with_objects(
    scene: &[u8],
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: fas::Limits,
    day_frame: f64,
    map_animation_frame: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
) -> io::Result<Option<MapPose>> {
    let day = crate::ambient::ambient_channel_frame(day_frame)?;
    sample_map_pose_with_objects_at_frame(
        scene,
        slot4,
        segment_limit,
        limits,
        day,
        map_animation_frame,
        objects,
    )
}

/// Direct native background frame; controller before/after rules own its range.
pub fn sample_map_pose_with_objects_at_frame(
    scene: &[u8],
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: fas::Limits,
    day: f32,
    map_animation_frame: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
) -> io::Result<Option<MapPose>> {
    sample_map_pose_with_objects_and_root_at_frame(
        scene,
        slot4,
        segment_limit,
        limits,
        day,
        map_animation_frame,
        objects,
        None,
    )
}

/// Native BackgroundProcess's Root SetPosition precedes its SAF writes. The
/// loader's node identity belongs to the first FSS tree; it is not a world or
/// camera translation. Static maps also retain and publish this hierarchy store.
pub fn sample_map_pose_with_objects_and_root_at_frame(
    scene: &[u8],
    slot4: Option<&[u8]>,
    segment_limit: usize,
    limits: fas::Limits,
    day: f32,
    map_animation_frame: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    root_position: Option<(usize, [f32; 3])>,
) -> io::Result<Option<MapPose>> {
    if !day.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "background node frame is nonfinite",
        ));
    }
    let animation = slot4
        .map(|bytes| fas::parse(bytes, segment_limit, limits))
        .transpose()?
        .flatten();
    if animation.is_none() && root_position.is_none() {
        return Ok(None);
    }
    let segments = chain::segments(scene, segment_limit)?;
    let trees = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .count();
    let Some((tree_index, tree_segment)) = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .enumerate()
        .next()
    else {
        return Ok(None);
    };
    let tree = ssf::parse(tree_segment, segment_limit, segment_limit)?;
    if root_position.is_some_and(|(index, _)| index >= tree.nodes.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "background Root SetPosition binding is outside the first FSS tree",
        ));
    }
    let positions: Vec<_> = root_position.into_iter().collect();
    let mut rows: Vec<MapTrackRow> = Vec::new();
    let mut scene_pose = if let Some(animation) = animation.as_ref() {
        let mut pose = Pose::prepare(&animation)?;
        let mut scratch = Scratch::new();
        scratch.prepare(&animation)?;
        let bindings = crate::pose::bind_tracks_cached(&tree, &animation, 0)?;
        rows.try_reserve_exact(animation.tracks.len())
            .map_err(io::Error::other)?;
        for (index, track) in animation.tracks.iter().enumerate() {
            let name = String::from_utf8_lossy(track.name_bytes()).into_owned();
            let clock = MapTrackClock::for_name(&name);
            let mut frame = match clock {
                MapTrackClock::DayFrame => Some(day),
                MapTrackClock::MapAnimation if !track.script_only() => map_animation_frame,
                MapTrackClock::MapAnimation => None,
                MapTrackClock::Halted => None,
            };

            let node = bindings.tracks.get(index).and_then(|binding| binding.node);
            if clock != MapTrackClock::DayFrame
                && let Some(object) = objects.iter().find(|object| Some(object.node) == node)
                && (object.written_this_run
                    || clock == MapTrackClock::Halted
                    || track.script_only())
            {
                frame = Some(object.frame);
            }
            let mut channel_types = Vec::new();
            channel_types
                .try_reserve_exact(track.channels.len())
                .map_err(io::Error::other)?;
            channel_types.extend(track.channels.iter().map(|channel| channel.type_id));
            rows.push(MapTrackRow {
                track: index,
                name,
                clock,
                frame,
                channel_types,
                node: None,
            });
        }

        sample_into_with(&animation, true, &mut pose, &mut scratch, |index, _| {
            rows.get(index).and_then(|row| row.frame)
        })?;
        let scene_pose = ScenePose::apply_with_set_positions(
            &tree,
            tree_segment.offset,
            &animation,
            map_animation_frame.unwrap_or(day),
            &pose,
            true,
            &positions,
        )?;
        for (row, binding) in rows.iter_mut().zip(scene_pose.bindings()) {
            row.node = binding.node;
        }
        scene_pose
    } else {
        ScenePose::from_set_positions(tree_segment.offset, &positions)?
    };
    let mut runtime_root = lycoris_assets::transform::translated_root([0.0; 3])?;
    if let Some((node, _)) = root_position
        && tree.nodes[node].category() == 3
    {
        scene_pose.set_background_runtime_root(node)?;
        runtime_root = scene_pose.runtime_root_matrix(node, runtime_root)?;
    }
    let matrices = lycoris_assets::lights::evaluate_tree_with(
        &tree,
        &segments,
        runtime_root,
        crate::map_scene::package_scale_flag_mode(
            &segments,
            &crate::map_scene::MapSceneLimits::default(),
        )?,
        segment_limit,
        |index, local| {
            (
                scene_pose.node(index).local_transform(local),
                scene_pose.node(index).target_roll,
            )
        },
    )?;
    let light_nodes = lycoris_assets::lights::bind(&tree, &segments, segment_limit)?
        .into_iter()
        .map(|light| {
            (
                light.node_index,
                light.name.map(|name| {
                    String::from_utf8_lossy(name)
                        .trim_end_matches('\0')
                        .to_owned()
                }),
            )
        })
        .collect();
    Ok(Some(MapPose {
        tree_offset: tree_segment.offset,
        tree_index,
        trees,
        day_frame: day,
        map_animation_frame,
        pose: scene_pose,
        matrices,
        light_nodes,
        rows,
    }))
}

/// A stable identity for one sampled map pose, so a consumer keyed by content
/// re-uploads exactly when the pose moved.
///
/// FNV-1a over the bit patterns of every lane the pose writes into a node —
/// the rule `TickSnapshot::digest` and
/// `crate::pose::ScenePose::paint_identity` already state. The frame is not folded,
/// so two frames that happen to sample equal still key equal, which is the
/// honest answer: an unmoved pose is unmoved content.
#[must_use]
pub fn pose_digest(pose: &ScenePose) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut fold = |value: u32| {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(PRIME);
        }
    };
    let fold_option = |value: Option<f32>, fold: &mut dyn FnMut(u32)| match value {
        Some(value) => {
            fold(1);
            fold(value.to_bits());
        }
        None => fold(0),
    };
    if let Some(root) = pose.background_runtime_root() {
        fold(0x5343_344a);
        fold(root as u32);
    }
    for index in 0..pose.node_count() {
        let node = pose.node(index);
        fold_option(node.visibility, &mut fold);
        fold(u32::from(node.colour_rate_written));
        if node.extra_alpha_applied {
            fold(0x414c_5048);
        }
        if let Some(flags) = node.persistence_flags_59d {
            fold(0x5950_059d);
            fold(u32::from(flags));
        }
        for lane in node.colour_rate {
            fold(lane.to_bits());
        }
        match node.rgba_colour {
            Some(colour) => {
                fold(1);
                for lane in colour {
                    fold(lane.to_bits());
                }
            }
            None => fold(0),
        }
        fold_option(node.rgba_alpha, &mut fold);
        for component in node.rgba_components {
            fold_option(component, &mut fold);
        }
        fold_option(node.target_roll, &mut fold);
        for component in node.uv_modifier {
            fold_option(component, &mut fold);
        }
        for vector in [node.wave_filter.angles, node.wave_filter.amplitudes] {
            match vector {
                Some(vector) => {
                    fold(1);
                    for value in vector {
                        fold(value.to_bits());
                    }
                }
                None => fold(0),
            }
        }
        fold_option(node.wave_filter.inner_alpha, &mut fold);
        for vector in [node.block_filter.first_wave, node.block_filter.second_wave] {
            match vector {
                Some(vector) => {
                    fold(1);
                    for value in vector {
                        fold(value.to_bits());
                    }
                }
                None => fold(0),
            }
        }
        fold_option(node.block_filter.alpha, &mut fold);
        match node.position {
            Some(position) => {
                fold(1);
                for lane in position {
                    fold(lane.to_bits());
                }
            }
            None => fold(0),
        }
        match node.rotation {
            Some(rotation) => {
                fold(1);
                for lane in rotation {
                    fold(lane.to_bits());
                }
            }
            None => fold(0),
        }
        match node.scale {
            Some(scale) => {
                fold(1);
                for lane in scale {
                    fold(lane.to_bits());
                }
            }
            None => fold(0),
        }
        if node.scale_axis.iter().any(Option::is_some) {
            fold(0x5343_414c);
            for lane in node.scale_axis {
                fold_option(lane, &mut fold);
            }
        }
        if let Some(parent) = node.link_parent {
            fold(0x4c49_4e4b);
            fold(parent as u32);
        }
        for lane in node.position_axis {
            fold_option(lane, &mut fold);
        }
        for lane in node.texture_shift {
            fold_option(lane, &mut fold);
        }
    }
    for write in pose.morph_writes() {
        fold(write.node as u32);
        fold(write.target_id);
        fold(write.weight.to_bits());
    }
    for wave in pose.wave_writes() {
        wave.fold_digest(&mut fold);
    }
    if !pose.texture_writes().is_empty() {
        let material = pose.material_identity();
        fold(material as u32);
        fold((material >> 32) as u32);
    }
    hash
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PoseDigestParts {
    pub geometry: u64,

    pub colour: u64,
}

/// [`pose_digest`]'s two halves, folded over the same lanes in the same order.
///
/// The union of the two lane sets is exactly the lane set [`pose_digest`]
/// folds, which `the_two_digest_halves_cover_every_lane_pose_digest_folds`
/// checks lane by lane; the values differ because each half is its own FNV-1a
/// stream, and neither is a substitute for the other.
#[must_use]
pub fn pose_digest_parts(pose: &ScenePose) -> PoseDigestParts {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut geometry = OFFSET;
    let mut colour = OFFSET;
    let fold_into = |hash: &mut u64, value: u32| {
        for byte in value.to_le_bytes() {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(PRIME);
        }
    };
    fold_into(&mut geometry, pose.node_count() as u32);
    if let Some(root) = pose.background_runtime_root() {
        fold_into(&mut geometry, 0x5343_344a);
        fold_into(&mut geometry, root as u32);
    }
    for index in 0..pose.node_count() {
        let node = pose.node(index);

        fold_into(&mut geometry, u32::from(node.extends_transparent()));
        match node.visibility {
            Some(value) => {
                fold_into(&mut geometry, 1);
                fold_into(&mut geometry, value.to_bits());
            }
            None => fold_into(&mut geometry, 0),
        }
        match node.target_roll {
            Some(value) => {
                fold_into(&mut geometry, 1);
                fold_into(&mut geometry, value.to_bits());
            }
            None => fold_into(&mut geometry, 0),
        }
        for lane in node.uv_modifier.iter().chain(&node.texture_shift) {
            match lane {
                Some(value) => {
                    fold_into(&mut geometry, 1);
                    fold_into(&mut geometry, value.to_bits());
                }
                None => fold_into(&mut geometry, 0),
            }
        }
        for vector in [node.wave_filter.angles, node.wave_filter.amplitudes] {
            match vector {
                Some(vector) => {
                    fold_into(&mut geometry, 1);
                    for value in vector {
                        fold_into(&mut geometry, value.to_bits());
                    }
                }
                None => fold_into(&mut geometry, 0),
            }
        }
        match node.wave_filter.inner_alpha {
            Some(value) => {
                fold_into(&mut geometry, 1);
                fold_into(&mut geometry, value.to_bits());
            }
            None => fold_into(&mut geometry, 0),
        }
        for vector in [node.block_filter.first_wave, node.block_filter.second_wave] {
            match vector {
                Some(vector) => {
                    fold_into(&mut geometry, 1);
                    for value in vector {
                        fold_into(&mut geometry, value.to_bits());
                    }
                }
                None => fold_into(&mut geometry, 0),
            }
        }
        match node.block_filter.alpha {
            Some(value) => {
                fold_into(&mut geometry, 1);
                fold_into(&mut geometry, value.to_bits());
            }
            None => fold_into(&mut geometry, 0),
        }
        match node.position {
            Some(position) => {
                fold_into(&mut geometry, 1);
                for lane in position {
                    fold_into(&mut geometry, lane.to_bits());
                }
            }
            None => fold_into(&mut geometry, 0),
        }
        match node.rotation {
            Some(rotation) => {
                fold_into(&mut geometry, 1);
                for lane in rotation {
                    fold_into(&mut geometry, lane.to_bits());
                }
            }
            None => fold_into(&mut geometry, 0),
        }
        match node.scale {
            Some(scale) => {
                fold_into(&mut geometry, 1);
                for lane in scale {
                    fold_into(&mut geometry, lane.to_bits());
                }
            }
            None => fold_into(&mut geometry, 0),
        }
        if node.scale_axis.iter().any(Option::is_some) {
            fold_into(&mut geometry, 0x5343_414c);
            for lane in node.scale_axis {
                match lane {
                    Some(value) => {
                        fold_into(&mut geometry, 1);
                        fold_into(&mut geometry, value.to_bits());
                    }
                    None => fold_into(&mut geometry, 0),
                }
            }
        }
        if let Some(parent) = node.link_parent {
            fold_into(&mut geometry, 0x4c49_4e4b);
            fold_into(&mut geometry, parent as u32);
        }
        for lane in node.position_axis {
            match lane {
                Some(value) => {
                    fold_into(&mut geometry, 1);
                    fold_into(&mut geometry, value.to_bits());
                }
                None => fold_into(&mut geometry, 0),
            }
        }
        // Colour half.
        fold_into(&mut colour, u32::from(node.colour_rate_written));
        if node.extra_alpha_applied {
            fold_into(&mut colour, 0x414c_5048);
        }
        if let Some(flags) = node.persistence_flags_59d {
            fold_into(&mut colour, 0x5950_059d);
            fold_into(&mut colour, u32::from(flags));
        }
        for lane in node.colour_rate {
            fold_into(&mut colour, lane.to_bits());
        }
        match node.rgba_colour {
            Some(value) => {
                fold_into(&mut colour, 1);
                for lane in value {
                    fold_into(&mut colour, lane.to_bits());
                }
            }
            None => fold_into(&mut colour, 0),
        }
        match node.rgba_alpha {
            Some(value) => {
                fold_into(&mut colour, 1);
                fold_into(&mut colour, value.to_bits());
            }
            None => fold_into(&mut colour, 0),
        }
        for lane in node.rgba_components {
            match lane {
                Some(value) => {
                    fold_into(&mut colour, 1);
                    fold_into(&mut colour, value.to_bits());
                }
                None => fold_into(&mut colour, 0),
            }
        }
    }
    for write in pose.morph_writes() {
        fold_into(&mut geometry, write.node as u32);
        fold_into(&mut geometry, write.target_id);
        fold_into(&mut geometry, write.weight.to_bits());
    }
    for wave in pose.wave_writes() {
        wave.fold_digest(&mut |value| fold_into(&mut geometry, value));
    }
    if !pose.texture_writes().is_empty() {
        let material = pose.material_identity();
        fold_into(&mut geometry, material as u32);
        fold_into(&mut geometry, (material >> 32) as u32);
    }
    PoseDigestParts { geometry, colour }
}

/// The billboard nodes of the map's first `FSS\0` tree, the one [`MapPose`]
/// poses. CRendererObject::Run calls CHierarchicalObject::Run (USA 1CE5A0),
/// which turns an object whose +0x6C has 0x80/0x100/0x200 set (node
/// attributes 0x10/0x20/0x40) to the current camera every Run
/// (gpCameraManager+0x94, 1CE5D4), map objects such as `WLD_moon01` among
/// them. Every map keeps its billboards in that tree.
///
/// CBackGround::AttachData_Main (275958) also gives each billboard's parent
/// that has a parent of its own a compensation (CAutoRateManager::
/// CompensationBillBoard 26E050 → 26DED0, kind 9): CAutoRate::Run sets its
/// posture to the inverse of its parent's world matrix (270E58..270EB4), so
/// the billboard faces the camera in world space under a turned parent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MapBillboards {
    tree_offset: usize,
    node_count: usize,
    /// Node index, attributes and authored local rotation.
    nodes: Vec<(usize, u32, [f32; 4])>,
    /// Each compensated parent, and its ancestors from the root down with
    /// their authored local rotations.
    compensated: Vec<(usize, Vec<(usize, [f32; 4])>)>,
}

impl MapBillboards {
    pub fn read(scene: &[u8], segment_limit: usize) -> io::Result<Self> {
        let segments = chain::segments(scene, segment_limit)?;
        let Some(tree_segment) = segments.iter().find(|segment| segment.magic == *b"FSS\0") else {
            return Ok(Self::default());
        };
        let tree = ssf::parse(tree_segment, segment_limit, segment_limit)?;
        let parents = tree.hierarchy()?.parents;
        let parent = |index: usize| parents.get(index).copied().flatten();
        let mut nodes = Vec::new();
        let mut compensated: Vec<(usize, Vec<(usize, [f32; 4])>)> = Vec::new();
        for (index, node) in tree.nodes.iter().enumerate() {
            let attributes = node.attributes()?;
            if attributes & lycoris_engine::node_billboard::BILLBOARD_AXES == 0 {
                continue;
            }
            nodes.push((index, attributes, node.local_transform()?.rotation));
            let Some(target) = parent(index).filter(|target| parent(*target).is_some()) else {
                continue;
            };
            if compensated.iter().any(|(held, _)| *held == target) {
                continue;
            }
            let mut ancestors = Vec::new();
            let mut at = parent(target);
            while let Some(ancestor) = at {
                if ancestors.len() >= tree.nodes.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "map billboard parent chain loops",
                    ));
                }
                let authored = tree
                    .nodes
                    .get(ancestor)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "map billboard ancestor outside tree",
                        )
                    })?
                    .local_transform()?
                    .rotation;
                ancestors.push((ancestor, authored));
                at = parent(ancestor);
            }
            ancestors.reverse();
            compensated.push((target, ancestors));
        }
        Ok(Self {
            tree_offset: tree_segment.offset,
            node_count: tree.nodes.len(),
            nodes,
            compensated,
        })
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Turn every billboard node to the camera whose world matrix is
    /// `camera_world`. ToEuler reads the node's current rotation
    /// (+0x30, 1CE608), the sampled one or else the authored one, and only
    /// the axes the node names take the camera's angles.
    pub fn apply(&self, pose: &mut ScenePose, camera_world: &[[f32; 4]; 4]) -> io::Result<()> {
        let camera = lycoris_engine::node_billboard::camera_euler(camera_world);
        for &(index, attributes, authored) in &self.nodes {
            let current = pose.node(index).rotation.unwrap_or(authored);
            let rotation =
                lycoris_engine::node_billboard::billboard_rotation(current, camera, attributes);
            pose.set_node_rotation(self.tree_offset, self.node_count, index, rotation)?;
        }
        // The compensation is the last write to its parent, as on the
        // characters (`node_billboard`): the inverse of the ancestors' world
        // rotation, composed parent first as `compose_node` does.
        for (target, ancestors) in &self.compensated {
            let mut world = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            for &(ancestor, authored) in ancestors {
                let rotation = pose.node(ancestor).rotation.unwrap_or(authored);
                let local = lycoris_engine::dynamics::quaternion_rows(rotation, [0.0; 3]);
                world = std::array::from_fn(|row| {
                    std::array::from_fn(|column| {
                        (0..3).map(|k| world[row][k] * local[k][column]).sum()
                    })
                });
            }
            let mut inverse = [[0.0; 4]; 4];
            for row in 0..3 {
                for column in 0..3 {
                    inverse[row][column] = world[column][row];
                }
            }
            inverse[3][3] = 1.0;
            let q = lycoris_engine::dynamics::quaternion_from_matrix(&inverse);
            let length = q.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
            if !(length > 0.0) {
                continue;
            }
            pose.set_node_rotation(
                self.tree_offset,
                self.node_count,
                *target,
                q.map(|lane| lane / length),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/map_pose/tests.rs"]
mod tests;
