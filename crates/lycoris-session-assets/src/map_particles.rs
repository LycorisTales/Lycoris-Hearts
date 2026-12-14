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
        // Bound what this cache holds, not the lifetime of external snapshots.
        // Removing a shared Arc leaves their pack alive and makes room for the
        // new map; otherwise eight held maps would block further loading.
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

// Resolve indices within the current tree. The signed count and node array
// follow the fixed portion of the particle record.
fn bind_winds(
    payload: &[u8],
    tree: &ssf::Tree<'_>,
    segments: &[chain::Segment<'_>],
    tree_base: usize,
    matrices: &[Option<NodeMatrices>],
) -> io::Result<Vec<lycoris_engine::particles::wind::Wind>> {
    use lycoris_formats::reader::Reader;
    let mut winds = Vec::new();
    if payload.get(0x69).copied().unwrap_or_default() == 0 {
        return Ok(winds);
    }
    let reader = Reader::new(payload);
    let count = reader.u16(0x242).map_err(io::Error::other)? as i16;
    for i in 0..count.max(0) as usize {
        let index = reader.u32(0x250 + 4 * i).map_err(io::Error::other)? as usize;
        let Some(node) = tree.nodes.get(index) else {
            continue;
        };
        if !matches!(node.node_type(), 13 | 17) {
            continue;
        }
        let Some(segment) = node.referenced_segment(segments)? else {
            continue;
        };
        let Some(matrix) = matrices[index] else {
            continue;
        };
        let data = Reader::new(segments[segment].payload());
        let value = |at| data.u32(at).map(f32::from_bits).map_err(io::Error::other);
        winds.push(lycoris_engine::particles::wind::Wind {
            node: tree_base + index,
            world: transpose(&matrix.world),
            base: [value(0)?, value(4)?, value(8)?, 0.],
            range: [value(12)?, value(16)?, value(20)?, 0.],
            radius: if node.node_type() == 17 {
                Some(value(24)?)
            } else {
                None
            },
        });
    }
    Ok(winds)
}

fn bind_deflectors(
    tree_offset: usize,
    payload: &[u8],
    tree: &ssf::Tree<'_>,
    segments: &[chain::Segment<'_>],
    tree_base: usize,
    matrices: &[Option<NodeMatrices>],
) -> io::Result<Vec<lycoris_engine::particles::deflector::Deflector>> {
    use lycoris_engine::particles::deflector::{Deflector, Shape};
    use lycoris_formats::reader::Reader;
    let reader = Reader::new(payload);
    if payload.get(0x6a).copied().unwrap_or(0) == 0 {
        return Ok(Vec::new());
    }
    let count = reader.u16(0x242).map_err(io::Error::other)? as i16;
    let mut result = Vec::new();
    for i in 0..count.max(0) as usize {
        let index = reader.u32(0x250 + i * 4).map_err(io::Error::other)? as usize;
        let Some(node) = tree.nodes.get(index) else {
            continue;
        };
        if !matches!(node.node_type(), 11 | 12) {
            continue;
        }
        let Some(segment) = node.referenced_segment(segments)? else {
            continue;
        };
        let Some(matrix) = matrices[index] else {
            continue;
        };
        let data = Reader::new(segments[segment].payload());
        let scalar = |at| data.u32(at).map(f32::from_bits).map_err(io::Error::other);
        let (shape, friction, restitution) = if node.node_type() == 12 {
            (Shape::Sphere { radius: scalar(0)? }, scalar(4)?, scalar(8)?)
        } else {
            (
                Shape::Plane {
                    half_width: scalar(0)?,
                    half_depth: scalar(4)?,
                },
                scalar(8)?,
                scalar(12)?,
            )
        };
        let mut deflector = Deflector::new(
            tree_base + index,
            shape,
            friction,
            restitution,
            transpose(&matrix.world),
        );
        if node.node_type() == 11
            && segments[segment]
                .payload()
                .get(0x10)
                .is_some_and(|v| *v != 0)
            && let Ok(parent) = usize::try_from(node.parent()?)
            && let Some(mesh) = matrices.get(parent).copied().flatten()
            && let Some(wave) = tree.nodes.iter().find(|n| {
                matches!(n.node_type(), 0x46 | 0x47) && n.parent().ok() == Some(parent as i32)
            })
            && let Some(data_index) = wave.referenced_segment(segments)?
        {
            let source = Reader::new(segments[data_index].payload());
            deflector.wave = Some(lycoris_engine::particles::deflector::WaveLink {
                mesh: lycoris_engine::animation_colour::ColourObjectId {
                    tree_offset,
                    node: parent,
                },
                node: tree_base + parent,
                world: transpose(&mesh.world),
                normal: wave.node_type() == 0x47,
                strength: scalar(0x14)?,
                origin: [
                    f32::from_bits(source.u32(8).map_err(io::Error::other)?),
                    f32::from_bits(source.u32(12).map_err(io::Error::other)?),
                ],
            });
        }
        result.push(deflector);
    }
    Ok(result)
}

fn mesh_volume(
    tree: &ssf::Tree<'_>,
    segments: &[chain::Segment<'_>],
    parameters: &parameters::EmitterParameters,
    tree_base: usize,
    matrices: &[Option<NodeMatrices>],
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
    // The polygon object's own tree matrix; emission births through it.
    let object = matrices.get(node_index).copied().flatten().map(|matrix| {
        lycoris_engine::particles::MeshObject {
            node: tree_base + node_index,
            matrix: transpose(&matrix.world),
        }
    });
    Ok(Some(Arc::new(MeshVolume { records, object })))
}

/// The clock one track samples. A play-table row holds the object the play
/// command resolved, so a row drives only the track bound to that node; a
/// same-named copy elsewhere in the tree stays halted.
fn track_frame(
    node: Option<usize>,
    name: &[u8],
    script_only: bool,
    frame: Option<f32>,
    day: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
) -> Option<f32> {
    if name.starts_with(b"WLD_") {
        return day;
    }
    let halted = script_only || halted_by_name(name);
    if let Some(object) = objects
        .iter()
        .find(|object| Some(object.node) == node)
        .filter(|object| object.written_this_run || halted)
    {
        return Some(object.frame);
    }
    if halted {
        return None;
    }
    frame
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
            "map particle animation has more than one FSS tree",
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
                local: transform::created_local_transform(&tree, index)?,
                pivot: transform::created_transform(node.node_type(), node.pivot_transform()?),
                parent: hierarchy.parents[index],
                flags: node.authored_render_flags()?,
                root: node.category() == 3,
                composes: transform::composes_hierarchy_matrix(node.category(), node.node_type())
                    || matches!(node.node_type(), 10 | 11 | 13 | 17 | 29),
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
            return Err(unsupported("transform sample class mismatch"));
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
    sample_pose_with_position(cache, prepared, frame, day, objects, locals, euler, None)
}

pub(crate) fn sample_pose_with_position<'a>(
    cache: &'a mut Option<Sampler>,
    prepared: &Arc<lycoris_engine::world::map_particles::PreparedAnimation>,
    frame: Option<f32>,
    day: f32,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
    position_before_animation: Option<(usize, [f32; 3])>,
) -> io::Result<&'a Sampler> {
    sample_pose_with_camera(
        cache,
        prepared,
        frame,
        Some(day),
        objects,
        locals,
        euler,
        position_before_animation,
        None,
        &[],
    )
}

fn sample_pose_with_camera<'a>(
    cache: &'a mut Option<Sampler>,
    prepared: &Arc<lycoris_engine::world::map_particles::PreparedAnimation>,
    frame: Option<f32>,
    day: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
    position_before_animation: Option<(usize, [f32; 3])>,
    camera: Option<lycoris_engine::particles::frame::CameraFrame>,
    camera_nodes: &[(usize, u16)],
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
            return Err(unsupported("map particle sampler exceeds 64 MiB"));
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
        *locals = prepared
            .nodes
            .iter()
            .map(|node| {
                if node.root {
                    ssf::TransformChannels {
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        position: [0.0; 3],
                        scale: [1.0; 3],
                    }
                } else {
                    node.local
                }
            })
            .collect();
    }
    if locals.len() != prepared.nodes.len() {
        return Err(unsupported("map SAF checkpoint local count mismatch"));
    }
    if let Some((node, position)) = position_before_animation {
        locals
            .get_mut(node)
            .ok_or_else(|| {
                unsupported("background Root position binding exceeds prepared SAF tree")
            })?
            .position = position;
    }
    let bindings = &prepared.bindings;
    sample_into_with(animation, true, pose, scratch, |index, track| {
        track_frame(
            bindings.get(index).copied().flatten(),
            track.name_bytes(),
            track.script_only(),
            frame,
            day,
            objects,
        )
    })?;
    for (track, node) in bindings.iter().enumerate() {
        use lycoris_assets::animation::{PoseKind, pose_kind, try_sample_channel};
        let Some(node) = *node else { continue };
        let track = &animation.tracks[track];
        let Some(frame) = track_frame(
            Some(node),
            track.name_bytes(),
            track.script_only(),
            frame,
            day,
            objects,
        ) else {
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
            let value = try_sample_channel(channel, frame, scratch)
                .map_err(|error| unsupported(format!("map transform sample: {error:?}")))?;
            apply_transform(kind, value, &mut locals[node], euler)?;
        }
    }
    for &(node, flags) in camera_nodes {
        let local = locals
            .get_mut(node)
            .ok_or_else(|| unsupported("particle camera node exceeds prepared map locals"))?;
        lycoris_engine::particles::frame::apply(local, flags, camera)?;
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
            matrices[index] = Some(
                if position_before_animation.is_some_and(|(root, _)| root == index) {
                    let identity = ssf::TransformChannels {
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        position: [0.0; 3],
                        scale: [1.0; 3],
                    };
                    transform::compose_node(
                        locals[index],
                        identity,
                        None,
                        transform::CONSTRUCTED_OBJECT_FLAGS,
                        mode,
                    )?
                } else {
                    NodeMatrices {
                        base: math::IDENTITY,
                        world: math::IDENTITY,
                    }
                },
            );
            continue;
        }
        if !node.composes {
            continue;
        }
        let parent = node
            .parent
            .map(|parent| {
                matrices[parent].ok_or_else(|| {
                    unsupported("map particle emitter's parent matrix is unresolved")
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
    sample_with_position(cache, pack, frame, day, objects, locals, euler, None)
}

pub(crate) fn sample_with_position(
    cache: &mut Option<Sampler>,
    pack: &MapParticlePack,
    frame: Option<f32>,
    day: f32,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
    position_before_animation: Option<(usize, [f32; 3])>,
) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
    sample_with_camera(
        cache,
        pack,
        frame,
        Some(day),
        objects,
        locals,
        euler,
        position_before_animation,
        None,
        &[],
    )
}

pub(crate) fn sample_with_camera(
    cache: &mut Option<Sampler>,
    pack: &MapParticlePack,
    frame: Option<f32>,
    day: Option<f32>,
    objects: &[lycoris_engine::world::map_object_animation::Frame],
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
    position_before_animation: Option<(usize, [f32; 3])>,
    camera: Option<lycoris_engine::particles::frame::CameraFrame>,
    active: &[bool],
) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
    use lycoris_assets::animation::RawSample;
    use lycoris_engine::world::map_particles::{ParticleFrame, ParticleWrite};
    let Some(prepared) = pack.animation.as_ref() else {
        *cache = None;
        if let Some(hierarchy) = pack.camera_hierarchy.as_ref() {
            return sample_static_camera(
                pack,
                hierarchy,
                locals,
                position_before_animation,
                camera,
                active,
            );
        }
        let Some((root, position)) = position_before_animation else {
            return Ok(Vec::new());
        };
        if root >= pack.visibility_nodes.len() {
            return Err(unsupported(
                "background Root position exceeds prepared particle hierarchy",
            ));
        }
        let under_root = |node: usize| -> io::Result<bool> {
            let mut current = Some(node);
            for _ in 0..=pack.visibility_nodes.len() {
                let Some(index) = current else {
                    return Ok(false);
                };
                if index == root {
                    return Ok(true);
                }
                current = pack
                    .visibility_nodes
                    .get(index)
                    .ok_or_else(|| {
                        unsupported("static particle hierarchy parent is outside its prepared tree")
                    })?
                    .parent;
            }
            Err(unsupported(
                "static particle hierarchy contains a parent cycle",
            ))
        };
        let translated = |mut matrix: skin::MatrixRows, applies: bool| {
            if applies {
                // Particle matrices are transposed for the integrator.
                // Start from the immutable loader matrix on every Run.
                for axis in 0..3 {
                    matrix[3][axis] += position[axis];
                }
            }
            matrix
        };
        return pack
            .tree
            .iter()
            .enumerate()
            .map(|(slot, entry)| {
                let follows_root = under_root(entry.node_index)?;
                let mesh = entry
                    .mesh
                    .as_ref()
                    .and_then(|mesh| mesh.object)
                    .map(|object| {
                        Ok::<_, io::Error>(translated(object.matrix, under_root(object.node)?))
                    })
                    .transpose()?;
                Ok(ParticleFrame {
                    slot,
                    emitter: translated(entry.emitter_matrix, follows_root),
                    deflectors: entry
                        .parameters
                        .deflectors
                        .iter()
                        .map(|d| (d.node, d.world))
                        .chain(
                            entry
                                .parameters
                                .deflectors
                                .iter()
                                .filter_map(|d| d.wave.map(|w| (w.node, w.world))),
                        )
                        .chain(entry.parameters.winds.iter().map(|w| (w.node, w.world)))
                        .map(|(node, world)| Ok(translated(world, under_root(node)?)))
                        .collect::<io::Result<Vec<_>>>()?,
                    engine: (!entry.parameters.together).then(|| {
                        translated(
                            entry.engine_matrix,
                            follows_root && entry.parameters.follow_node,
                        )
                    }),
                    // A particle node is never Root, so its parent moves
                    // with Root exactly when the node does.
                    parent: entry
                        .parameters
                        .clip_out
                        .parent_world
                        .map(|parent| translated(parent, follows_root)),
                    mesh,
                    writes: Vec::new(),
                })
            })
            .collect();
    };
    let camera_nodes: Vec<_> = pack
        .tree
        .iter()
        .zip(active)
        .filter_map(|(entry, active)| {
            (*active && entry.camera_frame_flags & 0x380 != 0)
                .then_some((entry.node_index, entry.camera_frame_flags & 0x380))
        })
        .collect();
    let sampled = sample_pose_with_camera(
        cache,
        prepared,
        frame,
        day,
        objects,
        locals,
        euler,
        position_before_animation,
        camera,
        &camera_nodes,
    )?;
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

        let mut parent_world = None;
        let engine = if entry.parameters.together {
            None
        } else {
            let node = &prepared.nodes[entry.node_index];
            let parent = if entry.parameters.follow_node {
                node.parent.and_then(|parent| matrices[parent])
            } else {
                None
            };
            if entry.parameters.clip_out.parent_world.is_some() {
                parent_world = parent.map(|parent| transpose(&parent.world));
            }
            Some(transpose(
                &transform::compose_node(
                    if entry.parameters.follow_node {
                        locals[entry.node_index]
                    } else {
                        node.local
                    },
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
            mesh: mesh_frame(entry, matrices),
            deflectors: deflector_frames(entry, matrices),
            parent: parent_world,
            writes,
        });
    }
    Ok(output)
}

fn deflector_frames(
    entry: &ParticleTreeEmitter,
    matrices: &[Option<NodeMatrices>],
) -> Vec<skin::MatrixRows> {
    entry
        .parameters
        .deflectors
        .iter()
        .map(|d| (d.node, d.world))
        .chain(
            entry
                .parameters
                .deflectors
                .iter()
                .filter_map(|d| d.wave.map(|w| (w.node, w.world))),
        )
        .chain(entry.parameters.winds.iter().map(|w| (w.node, w.world)))
        .map(|(index, world)| {
            matrices
                .get(index)
                .copied()
                .flatten()
                .map_or(world, |node| transpose(&node.world))
        })
        .collect()
}

/// This frame's world matrix of the slot's volume-11 polygon object, read from
/// the same evaluated tree as its emitter (emission refreshes it).
fn mesh_frame(
    entry: &lycoris_engine::particles::ParticleTreeEmitter,
    matrices: &[Option<NodeMatrices>],
) -> Option<skin::MatrixRows> {
    let object = entry.mesh.as_ref()?.object?;
    let matrix = matrices.get(object.node).copied().flatten()?;
    Some(transpose(&matrix.world))
}

fn sample_static_camera(
    pack: &MapParticlePack,
    hierarchy: &lycoris_engine::world::map_particles::PreparedCameraHierarchy,
    locals: &mut Vec<ssf::TransformChannels>,
    position_before_animation: Option<(usize, [f32; 3])>,
    camera: Option<lycoris_engine::particles::frame::CameraFrame>,
    active: &[bool],
) -> io::Result<Vec<lycoris_engine::world::map_particles::ParticleFrame>> {
    use lycoris_engine::world::map_particles::ParticleFrame;
    if locals.is_empty() {
        *locals = hierarchy
            .nodes
            .iter()
            .map(|node| {
                if node.root {
                    ssf::TransformChannels {
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        position: [0.0; 3],
                        scale: [1.0; 3],
                    }
                } else {
                    node.local
                }
            })
            .collect();
    }
    if locals.len() != hierarchy.nodes.len()
        || hierarchy.authored_scale.len() != hierarchy.nodes.len()
    {
        return Err(unsupported(
            "map camera checkpoint local count differs from prepared hierarchy",
        ));
    }
    if let Some((node, position)) = position_before_animation {
        locals
            .get_mut(node)
            .ok_or_else(|| unsupported("map camera Root position exceeds prepared hierarchy"))?
            .position = position;
    }
    for (entry, active) in pack.tree.iter().zip(active) {
        if *active {
            let local = locals
                .get_mut(entry.node_index)
                .ok_or_else(|| unsupported("map camera emitter exceeds prepared hierarchy"))?;
            lycoris_engine::particles::frame::apply(
                local,
                entry.camera_frame_flags & 0x380,
                camera,
            )?;
        }
    }
    let mut matrices: Vec<Option<NodeMatrices>> = vec![None; hierarchy.nodes.len()];
    for &index in &hierarchy.order {
        let node = hierarchy
            .nodes
            .get(index)
            .ok_or_else(|| unsupported("map camera hierarchy order exceeds nodes"))?;
        let mode = if hierarchy.authored_scale[index] {
            ScaleFlagMode::Authored
        } else {
            ScaleFlagMode::ForceInherit
        };
        if node.root {
            let identity = ssf::TransformChannels {
                rotation: [0.0, 0.0, 0.0, 1.0],
                position: [0.0; 3],
                scale: [1.0; 3],
            };
            matrices[index] = Some(transform::compose_node(
                locals[index],
                identity,
                None,
                transform::CONSTRUCTED_OBJECT_FLAGS,
                mode,
            )?);
            continue;
        }
        if !node.composes {
            continue;
        }
        let parent = node
            .parent
            .map(|parent| {
                matrices
                    .get(parent)
                    .copied()
                    .flatten()
                    .ok_or_else(|| unsupported("map camera hierarchy parent has no matrix"))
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
    pack.tree
        .iter()
        .enumerate()
        .map(|(slot, entry)| {
            let emitter = matrices
                .get(entry.node_index)
                .copied()
                .flatten()
                .ok_or_else(|| unsupported("map camera emitter has no composed matrix"))?;
            let engine = if entry.parameters.together {
                None
            } else if entry.parameters.follow_node {
                Some(transpose(&emitter.world))
            } else {
                Some(entry.engine_matrix)
            };
            let parent = entry.parameters.clip_out.parent_world.and_then(|_| {
                let parent = hierarchy.nodes.get(entry.node_index)?.parent?;
                let parent = matrices.get(parent).copied().flatten()?;
                Some(transpose(&parent.world))
            });
            Ok(ParticleFrame {
                slot,
                emitter: transpose(&emitter.world),
                engine,
                mesh: mesh_frame(entry, &matrices),
                deflectors: deflector_frames(entry, &matrices),
                parent,
                writes: Vec::new(),
            })
        })
        .collect()
}

fn prepare_camera_hierarchy(
    package: &[u8],
) -> io::Result<Arc<lycoris_engine::world::map_particles::PreparedCameraHierarchy>> {
    use lycoris_engine::world::map_particles::{PreparedCameraHierarchy, PreparedNode};
    let mut prepared = PreparedCameraHierarchy {
        nodes: Vec::new(),
        order: Vec::new(),
        authored_scale: Vec::new(),
    };
    let segments = chain::segments(package, super::SEGMENT_LIMIT)?;
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
        let hierarchy = tree.hierarchy()?;
        let base = prepared.nodes.len();
        let authored_scale = tree
            .commands
            .iter()
            .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1));
        for (index, node) in tree.nodes.iter().enumerate() {
            prepared.nodes.push(PreparedNode {
                local: transform::created_local_transform(&tree, index)?,
                pivot: transform::created_transform(node.node_type(), node.pivot_transform()?),
                parent: hierarchy.parents[index].map(|parent| base + parent),
                flags: node.authored_render_flags()?,
                root: node.category() == 3,
                composes: transform::composes_hierarchy_matrix(node.category(), node.node_type())
                    || matches!(node.node_type(), 10 | 11 | 13 | 17 | 29),
            });
            prepared.authored_scale.push(authored_scale);
        }
        prepared
            .order
            .extend(hierarchy.order.into_iter().map(|index| base + index));
    }
    Ok(Arc::new(prepared))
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
                && !matches!(node.node_type(), 10 | 11 | 13 | 17)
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
                    "map particle tree node {index} references no LCTP emitter segment"
                ))
            })?;
            let emitter_segment = &segments[segment_index];
            if emitter_segment.magic != fisp::EMITTER_MAGIC {
                return Err(unsupported(format!(
                    "map particle node {index} references a non-LCTP segment"
                )));
            }
            let mut parameter_notes = Vec::new();
            let mut parameters =
                parameters::decode(emitter_segment.payload(), &mut parameter_notes)?.ok_or_else(
                    || {
                        unsupported(format!(
                            "particle creation for node {index} refused: {parameter_notes:?}"
                        ))
                    },
                )?;
            parameters.winds = bind_winds(
                emitter_segment.payload(),
                &tree,
                &segments,
                tree_base,
                &matrices,
            )?;
            parameters.deflectors = bind_deflectors(
                segment.offset,
                emitter_segment.payload(),
                &tree,
                &segments,
                tree_base,
                &matrices,
            )?;
            let mesh = mesh_volume(&tree, &segments, &parameters, tree_base, &matrices)?;
            diagnostics.extend(parameter_notes.into_iter().map(|note| {
                format!("map {map} node {index} particle emitter parameters: {note:?}")
            }));
            if let Some(node) = parameters.linked_birth.node.as_mut().filter(|n| **n > 0) {
                *node = node
                    .checked_add(i32::try_from(tree_base).map_err(io::Error::other)?)
                    .ok_or_else(|| unsupported("linked particle node overflow"))?;
            }
            if parameters.partner_node >= 0 {
                parameters.partner_node = parameters
                    .partner_node
                    .checked_add(i32::try_from(tree_base).map_err(io::Error::other)?)
                    .ok_or_else(|| unsupported("particle partner node overflow"))?;
            }
            let emitter_matrix = matrices[index]
                .ok_or_else(|| unsupported("map particle emitter's world matrix is unresolved"))?;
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
            // The engine takes its object flags from the node and links a
            // following engine to the parent node's object, whose matrix the
            // facing gate reads with 0x4000.
            parameters.clip_out.object_flags = node.object_flags()?;
            let parent_gate = ssf::OBJECT_FACING_GATE | ssf::OBJECT_FACING_USES_PARENT;
            if parameters.clip_out.object_flags & parent_gate == parent_gate {
                parameters.clip_out.parent_world = parent.map(|parent| transpose(&parent.world));
            }
            // The engine's own visibility gate, inherit bit and parent, as
            // tree creation gives them.
            parameters.clip_out.engine_gated = node.attributes()? & 8 != 0;
            parameters.clip_out.engine_inherits = node.authored_render_flags()? & 0x200 != 0;
            parameters.clip_out.engine_parent = if parameters.follow_node {
                hierarchy.parents[index].map(|parent| tree_base + parent)
            } else {
                None
            };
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
                            "map {map} node {index}: renderer {} attaches no texture; node has no material",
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

            let attributes = node.attributes()?;
            let camera_frame_flags = (if attributes & 0x10 != 0 { 0x80 } else { 0 })
                | (if attributes & 0x20 != 0 { 0x100 } else { 0 })
                | (if attributes & 0x40 != 0 { 0x200 } else { 0 })
                | (if *emitter_segment.payload().get(0x2c).ok_or_else(|| {
                    unsupported("map particle LCTP segment has no camera-frame byte")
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
                specified_camera: node.uses_specified_camera(),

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
        return Err(unsupported("map particle trees exceed 256 emitters"));
    }
    let content_digest = lycoris_core::digest::Digest::digest_hex(&package);
    let camera_hierarchy = emitters
        .iter()
        .any(|entry| entry.camera_frame_flags & 0x380 != 0)
        .then(|| prepare_camera_hierarchy(&package))
        .transpose()?;
    let pack = MapParticlePack {
        map,
        source_address: address,
        content_digest,
        package: Arc::from(package),
        animation: None,
        camera_hierarchy,
        tree: emitters,
        names,
        visibility_nodes,
        materials,
        diagnostics,
    };
    if pack.retained_bytes() > 64 * 1024 * 1024 {
        return Err(unsupported(
            "particle tree source and materials exceed 64 MiB",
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
        // POINT and broad-line engines are complete without textures.
        // Their render consumer reads the authored attribute state directly.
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
        .ok_or_else(|| unsupported("particle texture image missing"))?;
    let offset = chain
        .fisp
        .ok_or_else(|| unsupported("particle texture FISP missing"))?;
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
