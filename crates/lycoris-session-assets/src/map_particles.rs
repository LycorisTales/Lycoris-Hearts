use lycoris_assets::{
    skin,
    transform::{self, NodeMatrices, ScaleFlagMode},
};
use lycoris_engine::{
    particles::{MeshVolume, MeshVolumeRecord, ParticleTreeEmitter, math, parameters},
    world::{MapParticlePack, MapParticleRefusal, ParticleMaterial, ParticleVisibilityNode},
};
use lycoris_formats::{chain, fisp, model, ssf};
use std::{collections::BTreeMap, io, sync::Arc};

/// `pinned` names the maps the engine currently holds in its background
/// slots. They are never evicted: each Run re-asks the provider for every
/// resident map, so evicting one only forces its whole archive to be decoded
/// again on the next Run (two resident maps evicting each other cost ~600 ms
/// per Run on map 160 with 524).
pub(crate) fn cache(
    entries: &mut BTreeMap<u32, Option<Arc<MapParticlePack>>>,
    map: u32,
    pack: Option<Arc<MapParticlePack>>,
    pinned: &[u32],
) {
    if entries.contains_key(&map) {
        return;
    }
    let incoming = pack.as_ref().map_or(0, |pack| pack.retained_bytes());
    if incoming > 64 * 1024 * 1024 {
        return;
    }
    while entries.len() >= 8
        || entries
            .values()
            .flatten()
            .map(|pack| pack.retained_bytes())
            .sum::<usize>()
            .saturating_add(incoming)
            > 64 * 1024 * 1024
    {
        let victim = entries
            .iter()
            .filter(|(key, _)| !pinned.contains(key))
            .find_map(|(key, pack)| {
                pack.as_ref()
                    .is_none_or(|pack| Arc::strong_count(pack) == 1)
                    .then_some(*key)
            })
            .or_else(|| entries.keys().copied().find(|key| !pinned.contains(key)));
        let Some(victim) = victim else {
            return;
        };
        // Bound this cache's ownership, not the lifetime of external snapshots.
        // Removing a shared Arc leaves their pack alive and admits the new map;
        // otherwise eight retained maps permanently prevent further loading.
        entries.remove(&victim);
    }
    entries.insert(map, pack);
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

fn transpose(matrix: &skin::MatrixRows) -> skin::MatrixRows {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[column][row]))
}

fn mesh_volume(
    tree: &ssf::Tree<'_>,
    segments: &[chain::Segment<'_>],
    parameters: &parameters::EmitterParameters,
) -> io::Result<Option<Arc<MeshVolume>>> {
    if parameters.volume != parameters::Volume::Mesh {
        return Ok(None);
    }
    let node_index = usize::try_from(parameters.node)
        .map_err(|_| unsupported("volume 11 SSFPARTICLE+0x10 mesh node is negative"))?;
    let node = tree.nodes.get(node_index).ok_or_else(|| {
        unsupported(format!(
            "volume 11 SSFPARTICLE+0x10 mesh node {node_index} is outside its FSS"
        ))
    })?;
    let segment_index = node.referenced_segment(segments)?.ok_or_else(|| {
        unsupported(format!(
            "volume 11 mesh node {node_index} has no attached FPS segment"
        ))
    })?;
    let segment = segments.get(segment_index).ok_or_else(|| {
        unsupported(format!(
            "volume 11 mesh node {node_index} references segment {segment_index} outside the chain"
        ))
    })?;
    if segment.magic != *b"FPS\0" {
        return Err(unsupported(format!(
            "volume 11 mesh node {node_index} references non-FPS segment {:?}",
            segment.magic
        )));
    }
    let source_records = lycoris_formats::fps::records(segment, super::NODE_LIMIT)?;
    let prepared = model::prepare(
        segment,
        lycoris_formats::fps::POSITION_DIVISOR,
        lycoris_formats::fps::Record::polygon_vif_profile(),
        model::Limits {
            records: super::NODE_LIMIT,
            vertices: super::NODE_LIMIT,
            triangles: super::NODE_LIMIT,
        },
    )?;
    if source_records.len() != prepared.meshes.len() || source_records.is_empty() {
        return Err(unsupported(
            "volume 11 mesh record walk is empty or disagrees with decoded geometry",
        ));
    }
    let mut records = Vec::new();
    records
        .try_reserve_exact(source_records.len())
        .map_err(io::Error::other)?;
    for (source, mesh) in source_records.into_iter().zip(prepared.meshes) {
        let positions = mesh.geometry.positions;
        let normals = mesh.geometry.normals.ok_or_else(|| {
            unsupported(format!(
                "volume 11 FPS record {:#x} has no stored normal stream",
                source.offset
            ))
        })?;
        if positions.is_empty() || positions.len() != normals.len() {
            return Err(unsupported(format!(
                "volume 11 FPS record {:#x} position/normal shape is invalid",
                source.offset
            )));
        }
        records.push(MeshVolumeRecord {
            flags: source.flags,
            positions,
            normals,
        });
    }
    Ok(Some(Arc::new(MeshVolume { records })))
}

fn track_frame(
    name: &[u8],
    script_only: bool,
    frame: Option<f32>,
    day: f32,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
) -> Option<f32> {
    if name.starts_with(b"WLD_") {
        return Some(day);
    }
    let halted = script_only || halted_by_name(name);
    if let Some(object) = objects
        .iter()
        .find(|object| object_named(object, name))
        .filter(|object| object.written_this_run || halted)
    {
        return Some(object.frame);
    }
    if halted {
        return None;
    }
    frame
}

fn object_named(object: &lycoris_engine::world::map_object_animation::Frame, name: &[u8]) -> bool {
    object.name.starts_with(name) && object.name.get(name.len()).copied().unwrap_or(0) == 0
}

fn halted_by_name(name: &[u8]) -> bool {
    [
        "EVA_",
        "RailCam",
        "AnimCam",
        "BttlCam",
        "FocusDepth",
        "LFlareStr",
        "LGlareStr",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix.as_bytes()))
        || ["AmbientColor", "FogColor", "FogNear", "FogFar"]
            .iter()
            .any(|halt| name == halt.as_bytes())
}

fn bind(
    tree: &ssf::Tree<'_>,
    animation: &lycoris_formats::fas::Animation<'_>,
) -> Vec<Option<usize>> {
    let mut cursor = 0;
    animation
        .tracks
        .iter()
        .map(|track| {
            let hash = if track.name_hash != 0 {
                track.name_hash
            } else {
                track
                    .name
                    .iter()
                    .take(16)
                    .take_while(|byte| **byte != 0)
                    .fold(0i32, |hash, byte| hash.wrapping_add(i32::from(*byte as i8)))
                    as u32
            };
            for step in 0..tree.nodes.len() {
                let index = (cursor + step) % tree.nodes.len();
                let node = &tree.nodes[index];
                let stored = node
                    .data
                    .get(0x84..0x88)
                    .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                    .map(u32::from_le_bytes);
                let equal = node.name.is_some_and(|name| {
                    for at in 0..16 {
                        let left = name.get(at).copied().unwrap_or(0);
                        let right = track.name.get(at).copied().unwrap_or(0);
                        if left != right {
                            return false;
                        }
                        if left == 0 {
                            return true;
                        }
                    }
                    true
                });
                if stored == Some(hash) && equal {
                    cursor = index;
                    return Some(index);
                }
            }
            None
        })
        .collect()
}

/// Prepare during loading; neither FSS nor SAF is reparsed per Run.
pub(crate) fn prepare_animation(
    pack: &MapParticlePack,
    bytes: Vec<u8>,
) -> io::Result<Option<Arc<lycoris_engine::world::map_particles::PreparedAnimation>>> {
    prepare_animation_bytes(&pack.package, bytes)
}
pub(crate) fn prepare_animation_bytes(
    scene: &[u8],
    bytes: Vec<u8>,
) -> io::Result<Option<Arc<lycoris_engine::world::map_particles::PreparedAnimation>>> {
    use lycoris_engine::world::map_particles::{PreparedAnimation, PreparedNode};
    let Some(animation) =
        lycoris_formats::fas::parse(&bytes, super::SEGMENT_LIMIT, Default::default())?
    else {
        return Ok(None);
    };
    let segments = chain::segments(scene, super::SEGMENT_LIMIT)?;
    let mut trees = segments.iter().filter(|segment| segment.magic == *b"FSS\0");
    let Some(segment) = trees.next() else {
        return Ok(None);
    };
    if trees.next().is_some() {
        return Err(unsupported(
            "attach controller multi-FSS map particle animation binding untranscribed",
        ));
    }
    let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
    let hierarchy = tree.hierarchy()?;
    let bindings = bind(&tree, &animation);
    let nodes = tree
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            Ok(PreparedNode {
                local: transform::created_transform(node.node_type(), node.local_transform()?),
                pivot: transform::created_transform(node.node_type(), node.pivot_transform()?),
                parent: hierarchy.parents[index],
                flags: node.authored_render_flags()?,
                root: node.category() == 3,
                composes: transform::composes_hierarchy_matrix(node.category(), node.node_type())
                    || matches!(node.node_type(), 10 | 29),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let authored_scale = tree
        .commands
        .iter()
        .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1));
    let parsed =
        lycoris_formats::fas::OwnedAnimation::try_from_animation(animation, 32 * 1024 * 1024)?
            .ok_or_else(|| unsupported("map particle parsed SAF exceeds 32 MiB"))?;
    Ok(Some(Arc::new(PreparedAnimation {
        bytes,
        parsed,
        nodes,
        order: hierarchy.order,
        bindings,
        authored_scale,
    })))
}

/// Reusable scratch for the displayed map. Contains no simulation state.
pub(crate) struct Sampler {
    animation: Arc<lycoris_engine::world::map_particles::PreparedAnimation>,
    pub(crate) pose: lycoris_assets::animation::Pose,
    scratch: lycoris_assets::animation::Scratch,
    pub(crate) matrices: Vec<Option<NodeMatrices>>,
}

impl Sampler {
    /// Conservative accounting includes its pinned prepared source even if the
    /// map pack cache also holds it; ownership cannot disappear on eviction.
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.animation.retained_bytes()
            + self.pose.retained_bytes()
            + self.scratch.retained_bytes()
            + self.matrices.capacity() * std::mem::size_of::<Option<NodeMatrices>>()
    }
}

fn apply_transform(
    kind: lycoris_assets::animation::PoseKind,
    value: lycoris_assets::animation::Sample<'_>,
    local: &mut ssf::TransformChannels,
    euler: &mut [f32; 3],
) -> io::Result<()> {
    use lycoris_assets::animation::{PoseKind, Sample, max_euler_quaternion};
    match (kind, value) {
        (PoseKind::Position, Sample::Vector(value)) => local.position = value,
        (PoseKind::PositionAxis(axis), Sample::Scalar(value)) if axis < 3 => {
            local.position[usize::from(axis)] = value
        }
        (PoseKind::Rotation, Sample::Quaternion(value)) => local.rotation = value,
        (PoseKind::RotationAxis(axis), Sample::Scalar(value)) if axis < 3 => {
            euler[usize::from(axis)] = value;
            if axis == 2 {
                local.rotation = max_euler_quaternion(*euler)?;
            }
        }
        (PoseKind::Scale, Sample::Vector(value)) => local.scale = value,
        _ => {
            return Err(unsupported(
                "SetValue0x002340B0 transform sample class mismatch",
            ));
        }
    }
    Ok(())
}

pub(crate) fn sample_pose<'a>(
    cache: &'a mut Option<Sampler>,
    prepared: &Arc<lycoris_engine::world::map_particles::PreparedAnimation>,
    frame: Option<f32>,
    day: f32,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
) -> io::Result<&'a Sampler> {
    use lycoris_assets::animation::{Pose, Scratch, sample_into_with};
    let animation = prepared.parsed.animation();
    if cache
        .as_ref()
        .is_none_or(|cache| !Arc::ptr_eq(&cache.animation, prepared))
    {
        let mut scratch = Scratch::new();
        scratch.prepare(animation)?;
        *cache = Some(Sampler {
            animation: Arc::clone(prepared),
            pose: Pose::prepare(animation)?,
            scratch,
            matrices: vec![None; prepared.nodes.len()],
        });
        if cache
            .as_ref()
            .is_some_and(|cache| cache.retained_bytes() > 64 * 1024 * 1024)
        {
            *cache = None;
            return Err(unsupported("map particle sampler retention exceeds 64 MiB"));
        }
    }
    let Some(Sampler {
        pose,
        scratch,
        matrices,
        ..
    }) = cache.as_mut()
    else {
        return Err(unsupported("map sampler missing"));
    };
    if locals.is_empty() {
        *locals = prepared.nodes.iter().map(|node| node.local).collect();
    }
    if locals.len() != prepared.nodes.len() {
        return Err(unsupported("map SAF checkpoint local count mismatch"));
    }
    let bindings = &prepared.bindings;
    sample_into_with(animation, true, pose, scratch, |_, track| {
        track_frame(track.name_bytes(), track.script_only(), frame, day, objects)
    })?;
    for (track, node) in bindings.iter().enumerate() {
        use lycoris_assets::animation::{PoseKind, pose_kind, try_sample_channel};
        let Some(node) = *node else { continue };
        let track = &animation.tracks[track];
        let Some(frame) = track_frame(track.name_bytes(), track.script_only(), frame, day, objects)
        else {
            continue;
        };

        for channel in &track.channels {
            let kind = pose_kind(channel);
            if !matches!(
                kind,
                PoseKind::Position
                    | PoseKind::PositionAxis(_)
                    | PoseKind::Rotation
                    | PoseKind::RotationAxis(_)
                    | PoseKind::Scale
            ) {
                continue;
            };
            let value = try_sample_channel(channel, frame, scratch).map_err(|error| {
                unsupported(format!("map transform SetValue0x002340B0: {error:?}"))
            })?;
            apply_transform(kind, value, &mut locals[node], euler)?;
        }
    }
    let mode = if prepared.authored_scale {
        ScaleFlagMode::Authored
    } else {
        ScaleFlagMode::ForceInherit
    };
    matrices.fill(None);
    for &index in &prepared.order {
        let node = &prepared.nodes[index];
        if node.root {
            matrices[index] = Some(NodeMatrices {
                base: math::IDENTITY,
                world: math::IDENTITY,
            });
            continue;
        }
        if !node.composes {
            continue;
        }
        let parent = node
            .parent
            .map(|parent| {
                matrices[parent].ok_or_else(|| {
                    unsupported("MakeMatrix 0x001E0FE0 map particle parent unresolved")
                })
            })
            .transpose()?;
        matrices[index] = Some(transform::compose_node(
            locals[index],
            node.pivot,
            parent.as_ref().map(|parent| &parent.base),
            node.flags,
            mode,
        )?);
    }
    cache
        .as_ref()
        .ok_or_else(|| unsupported("map sampler missing after evaluation"))
}

pub(crate) fn sample(
    cache: &mut Option<Sampler>,
    pack: &MapParticlePack,
    frame: Option<f32>,
    day: f32,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
    use lycoris_assets::animation::RawSample;
    use lycoris_engine::world::map_particles::{ParticleFrame, ParticleWrite};
    let Some(prepared) = pack.animation.as_ref() else {
        *cache = None;
        return Ok(Vec::new());
    };
    let sampled = sample_pose(cache, prepared, frame, day, objects, locals, euler)?;
    let pose = &sampled.pose;
    let matrices = &sampled.matrices;
    let animation = prepared.parsed.animation();
    let bindings = &prepared.bindings;
    let mode = if prepared.authored_scale {
        ScaleFlagMode::Authored
    } else {
        ScaleFlagMode::ForceInherit
    };
    let mut output = Vec::with_capacity(pack.tree.len());
    for (slot, entry) in pack.tree.iter().enumerate() {
        let Some(Some(matrix)) = matrices.get(entry.node_index) else {
            continue;
        };
        let mut writes = Vec::new();
        for (track, bound) in bindings.iter().enumerate() {
            if *bound != Some(entry.node_index) {
                continue;
            }
            for (channel, source) in animation.tracks[track].channels.iter().enumerate() {
                if let Some(scalar) = pose
                    .scalars()
                    .iter()
                    .find(|value| value.track == track && value.channel == channel)
                    && matches!(source.type_id, 90 | 91..=94 | 98 | 115..=118 | 155..=176 | 179..=180 | 183..=184 | 187..=188 | 265 | 267)
                {
                    writes.push(ParticleWrite::Scalar {
                        id: source.type_id,
                        value: scalar.value,
                    });
                }
                if let Some(raw) = pose
                    .raw_values()
                    .iter()
                    .find(|value| value.track == track && value.channel == channel)
                    && let RawSample::Vector(value) = raw.value
                    && matches!(
                        source.type_id,
                        95 | 96 | 111
                            ..=114
                                | 136
                                | 153
                                | 154
                                | 157
                                | 158
                                | 177
                                | 178
                                | 181
                                | 182
                                | 185
                                | 186
                    )
                {
                    writes.push(ParticleWrite::Vector {
                        id: source.type_id,
                        value,
                    });
                }
            }
        }

        let engine = if entry.parameters.together {
            None
        } else {
            let node = &prepared.nodes[entry.node_index];
            let parent = if entry.parameters.follow_node {
                node.parent.and_then(|parent| matrices[parent])
            } else {
                None
            };
            Some(transpose(
                &transform::compose_node(
                    node.local,
                    node.pivot,
                    parent.as_ref().map(|parent| &parent.base),
                    node.flags,
                    mode,
                )?
                .world,
            ))
        };
        output.push(ParticleFrame {
            slot,
            emitter: transpose(&matrix.world),
            engine,
            writes,
        });
    }
    Ok(output)
}

pub(crate) fn decode(
    map: u32,
    address: String,
    package: Vec<u8>,
) -> io::Result<Option<Arc<MapParticlePack>>> {
    let segments = chain::segments(&package, super::SEGMENT_LIMIT)?;
    let mut emitters = Vec::new();
    let mut names: Vec<[u8; 16]> = Vec::new();
    let mut visibility_nodes = Vec::new();
    let mut materials = Vec::new();
    let mut diagnostics = Vec::new();
    let mut tree_base = 0usize;
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
        let visibility_count = visibility_nodes.len().saturating_add(tree.nodes.len());
        if visibility_count > (64 * 1024 * 1024) / std::mem::size_of::<ParticleVisibilityNode>() {
            return Err(unsupported("particle visibility hierarchy exceeds 64 MiB"));
        }
        visibility_nodes
            .try_reserve(tree.nodes.len())
            .map_err(io::Error::other)?;
        let has_particles = tree.nodes.iter().any(|node| node.node_type() == 10);
        if !has_particles {
            // Preserve flattened indices across FSS segments without adding a
            // new hierarchy requirement to segments that own no particles.
            visibility_nodes.resize(
                visibility_count,
                ParticleVisibilityNode {
                    name: [0; 16],
                    parent: None,
                    accepts_named_visibility: false,
                },
            );
            tree_base += tree.nodes.len();
            continue;
        }
        let mode = if tree
            .commands
            .iter()
            .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1))
        {
            ScaleFlagMode::Authored
        } else {
            ScaleFlagMode::ForceInherit
        };
        let hierarchy = tree.hierarchy()?;
        for (index, node) in tree.nodes.iter().enumerate() {
            let mut name = [0; 16];
            if let Some(authored) = node.name {
                for (slot, byte) in name.iter_mut().zip(authored) {
                    if *byte == 0 {
                        break;
                    }
                    *slot = *byte;
                }
            }
            visibility_nodes.push(ParticleVisibilityNode {
                name,
                parent: hierarchy.parents[index].map(|parent| tree_base + parent),
                accepts_named_visibility: node.category() != 1 && node.node_type() != 23,
            });
        }
        let mut matrices: Vec<Option<NodeMatrices>> = vec![None; tree.nodes.len()];
        for index in hierarchy.order {
            let node = &tree.nodes[index];
            if node.category() == 3 {
                // Background scene root, the same root map scene preparation
                // gives its hierarchy; unlike an actor it has no placement.
                matrices[index] = Some(NodeMatrices {
                    base: math::IDENTITY,
                    world: math::IDENTITY,
                });
                continue;
            }
            if !transform::composes_hierarchy_matrix(node.category(), node.node_type())
                && node.node_type() != 10
            {
                continue;
            }
            let parent = hierarchy.parents[index].map(|parent| matrices[parent]
                .ok_or_else(|| unsupported(format!("create tree particle hierarchy node {index} has unresolved parent {parent}"))))
                .transpose()?;
            matrices[index] = Some(transform::compose_node(
                node.local_transform()?,
                node.pivot_transform()?,
                parent.as_ref().map(|parent| &parent.base),
                node.authored_render_flags()?,
                mode,
            )?);
        }
        // Object registration follows FSS node order, not hierarchy traversal
        // order and not LCTP segment order.
        for (index, node) in tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.node_type() == 10)
        {
            let segment_index = node.referenced_segment(&segments)?.ok_or_else(|| {
                unsupported(format!(
                    "CreateTree 0x00250AA0 particle node {index} has no LCTP segment"
                ))
            })?;
            let emitter_segment = &segments[segment_index];
            if emitter_segment.magic != fisp::EMITTER_MAGIC {
                return Err(unsupported(format!(
                    "CreateTree 0x00250AA0 node {index} references non-LCTP segment"
                )));
            }
            let mut parameter_notes = Vec::new();
            let mut parameters =
                parameters::decode(emitter_segment.payload(), &mut parameter_notes)?.ok_or_else(
                    || {
                        unsupported(format!(
                            "CreateParticles 0x00248490 node {index} refused: {parameter_notes:?}"
                        ))
                    },
                )?;
            let mesh = mesh_volume(&tree, &segments, &parameters)?;
            diagnostics.extend(parameter_notes.into_iter().map(|note| {
                format!("map {map} node {index} CreateParticles 0x00248490: {note:?}")
            }));
            if parameters.partner_node >= 0 {
                parameters.partner_node = parameters
                    .partner_node
                    .checked_add(i32::try_from(tree_base).map_err(io::Error::other)?)
                    .ok_or_else(|| unsupported("particle partner node overflow"))?;
            }
            let emitter_matrix = matrices[index]
                .ok_or_else(|| unsupported("CreateTree 0x00250AFC particle matrix unresolved"))?;
            let parent = if parameters.follow_node {
                hierarchy.parents[index].and_then(|parent| matrices[parent])
            } else {
                None
            };
            let engine = transform::compose_node(
                node.local_transform()?,
                node.pivot_transform()?,
                parent.as_ref().map(|parent| &parent.base),
                node.authored_render_flags()?,
                mode,
            )?;
            let (material, sequence, loop_mode) = if parameters.together {
                (None, Vec::new(), fisp::LoopMode::Restart)
            } else {
                match material(&package, emitter_segment) {
                    Ok(material) => material,
                    Err(error) => {
                        let Some(refusal) = error
                            .get_ref()
                            .and_then(|error| error.downcast_ref::<MapParticleRefusal>())
                        else {
                            return Err(error);
                        };

                        diagnostics.push(format!(
                            "map {map} node {index} create particles: renderer {} attaches no texture (only modes 3/4/6 reach attach texture); the emitter is created and simulated and this node alone has no material",
                            refusal.renderer
                        ));
                        (None, Vec::new(), fisp::LoopMode::Restart)
                    }
                }
            };

            let mut name = [0u8; 16];
            if let Some(authored) = node.name {
                for (slot, byte) in name.iter_mut().zip(authored) {
                    if *byte == 0 {
                        break;
                    }
                    *slot = *byte;
                }
            }
            names.push(name);
            if parameters.together {
                visibility_nodes[tree_base + index].accepts_named_visibility = false;
            }

            let attributes = node.attributes()?;
            let camera_frame_flags = (if attributes & 0x10 != 0 { 0x80 } else { 0 })
                | (if attributes & 0x20 != 0 { 0x100 } else { 0 })
                | (if attributes & 0x40 != 0 { 0x200 } else { 0 })
                | (if *emitter_segment.payload().get(0x2c).ok_or_else(|| {
                    unsupported("CreateTree 0x00250BE8 LCTP camera-frame byte missing")
                })? != 0
                {
                    0x4
                } else {
                    0
                });
            emitters.push(ParticleTreeEmitter {
                node_index: tree_base + index,
                camera_frame_flags,
                multipass: node.multipass_membership()?,

                light_mask: node.light_mask()?,
                parameters,
                sequence,
                loop_mode,
                mesh,
                emitter_matrix: transpose(&emitter_matrix.world),
                engine_matrix: transpose(&engine.world),
                engine_inverse: math::inverse(&transpose(&engine.world)),
            });
            materials.push(material);
        }
        tree_base += tree.nodes.len();
    }
    if emitters.is_empty() {
        return Ok(None);
    }
    if emitters.len() > 256 {
        return Err(unsupported(
            "CreateTree 0x00250AA0 map particle emitter budget exceeds 256",
        ));
    }
    let content_digest = lycoris_core::sha256::Sha256::digest_hex(&package);
    let pack = MapParticlePack {
        map,
        source_address: address,
        content_digest,
        package: Arc::new(package),
        animation: None,
        tree: emitters,
        names,
        visibility_nodes,
        materials,
        diagnostics,
    };
    if pack.retained_bytes() > 64 * 1024 * 1024 {
        return Err(unsupported(
            "create tree particle source/material retention exceeds 64 MiB",
        ));
    }
    Ok(Some(Arc::new(pack)))
}

fn material(
    package: &[u8],
    segment: &chain::Segment<'_>,
) -> io::Result<(
    Option<ParticleMaterial>,
    Vec<fisp::SpriteRecord>,
    fisp::LoopMode,
)> {
    if matches!(segment.payload().get(fisp::EMITTER_MODE), Some(0 | 2)) {
        // Native POINT and broad-line engines are complete without textures.
        // Their render consumer reads SetAttribute's authored state directly.
        return Ok((None, Vec::new(), fisp::LoopMode::Restart));
    }
    let limits = fisp::Limits::default();
    let texture = fisp::emitter_texture(package, segment)?.ok_or_else(|| {
        let payload = segment.payload();
        match payload.get(fisp::EMITTER_MODE).copied() {
            Some(renderer @ (0..=2 | 5))
                if payload.len() >= parameters::PAYLOAD_BYTES
                    && payload.get(fisp::EMITTER_VERSION) == Some(&parameters::VERSION) =>
            {
                io::Error::new(io::ErrorKind::Unsupported, MapParticleRefusal { renderer })
            }
            _ => io::Error::new(
                io::ErrorKind::InvalidData,
                "create particles particle texture source is absent or invalid",
            ),
        }
    })?;
    let chain = fisp::emitter_chain(package, &texture, limits)?.ok_or_else(|| {
        unsupported("create particles database texture reference requires a live texture owner")
    })?;
    let fis_offset = chain
        .fis
        .ok_or_else(|| unsupported("AttachTexture 0x002159A0 particle image missing"))?;
    let offset = chain
        .fisp
        .ok_or_else(|| unsupported("AttachTexture 0x002159A0 particle FISP missing"))?;
    let pack = fisp::parse(package, offset, limits)?;
    let fisp::Selection::Element(index) = pack.select(texture.texture_id) else {
        return Err(unsupported(format!(
            "attach texture particle element {} out of range or engine overread",
            texture.texture_id
        )));
    };
    let element = &pack.elements[index];
    let sequences = (0..usize::from(element.passes))
        .map(|pass| element.sequence(pass).map(<[_]>::to_vec))
        .collect::<io::Result<Vec<_>>>()?;
    let alpha = (0..usize::from(element.passes))
        .map(|pass| element.alpha(pass))
        .collect::<io::Result<Vec<_>>>()?;
    let sequence = element.sequence(0)?.to_vec();
    Ok((
        Some(ParticleMaterial {
            fis_offset,
            csa: element.csa,
            tex0: element.tex0()?,
            alpha,
            sequences,
        }),
        sequence,
        element.loop_mode,
    ))
}

#[cfg(test)]
#[path = "../tests/unit/map_particles/cache_tests.rs"]
mod cache_tests;
