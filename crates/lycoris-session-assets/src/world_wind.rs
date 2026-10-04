//! Independent map force owner: valid even when a map has no particle tree.
use lycoris_assets::transform::{self, NodeMatrices, ScaleFlagMode};
use lycoris_engine::world::world_wind::{MapWindPack, WorldWind};
use lycoris_formats::{chain, ssf};
use std::{io, sync::Arc};

pub(crate) fn decode(
    map: u32,
    scene: &[u8],
    slot4: Option<&[u8]>,
) -> io::Result<Option<Arc<MapWindPack>>> {
    let segments = chain::segments(scene, super::SEGMENT_LIMIT)?;
    let mut winds = Vec::new();
    let mut node_base = 0;
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, super::NODE_LIMIT, super::NODE_LIMIT)?;
        if !tree.nodes.iter().any(|node| node.node_type() == 29) {
            node_base += tree.nodes.len();
            continue;
        }
        let hierarchy = tree.hierarchy()?;
        let mode = if tree
            .commands
            .iter()
            .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1))
        {
            ScaleFlagMode::Authored
        } else {
            ScaleFlagMode::ForceInherit
        };
        let mut matrices: Vec<Option<NodeMatrices>> = vec![None; tree.nodes.len()];
        for index in hierarchy.order {
            let node = &tree.nodes[index];
            if node.category() == 3 {
                matrices[index] = Some(NodeMatrices {
                    base: lycoris_engine::particles::math::IDENTITY,
                    world: lycoris_engine::particles::math::IDENTITY,
                });
                continue;
            }
            if !transform::composes_hierarchy_matrix(node.category(), node.node_type())
                && !matches!(node.node_type(), 10 | 29)
            {
                continue;
            }
            let parent = hierarchy.parents[index]
                .map(|parent| {
                    matrices[parent].ok_or_else(|| {
                        io::Error::other("WorldWind MakeMatrix0x001CBCEC unresolved parent")
                    })
                })
                .transpose()?;
            matrices[index] = Some(transform::compose_node(
                node.local_transform()?,
                node.pivot_transform()?,
                parent.as_ref().map(|parent| &parent.base),
                node.authored_render_flags()?,
                mode,
            )?);
        }
        for (index, node) in tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.node_type() == 29)
        {
            let referenced = node.referenced_segment(&segments)?.ok_or_else(|| {
                io::Error::other("CreateTree0x002529A4 world wind missing payload")
            })?;
            let data = segments[referenced].payload();
            let f = |offset| -> io::Result<f32> {
                Ok(f32::from_le_bytes(
                    data.get(offset..offset + 4)
                        .ok_or_else(|| {
                            io::Error::other("CreateTree0x00252A24 world wind short payload")
                        })?
                        .try_into()
                        .map_err(io::Error::other)?,
                ))
            };
            let matrix =
                matrices[index].ok_or_else(|| io::Error::other("world wind matrix unresolved"))?;
            winds.push(WorldWind {
                node: node_base + index,
                magnitude: f(0)?,
                randomness: f(4)?,
                direction: direction(&matrix.world),
                // CreateObject0x0024D1AC copies m_dwDefaultForceEmitterID;
                // .bss0x003ABC98 starts zero. No authored mask in this payload.
                exclusion_mask: 0,
            });
        }
        node_base += tree.nodes.len();
    }
    if winds.is_empty() {
        return Ok(None);
    }
    let animation = slot4
        .map(|bytes| super::map_particles::prepare_animation_bytes(scene, bytes.to_vec()))
        .transpose()?
        .flatten();
    let pack = MapWindPack {
        map,
        winds,
        animation,
    };
    if pack.retained_bytes() > 64 * 1024 * 1024 {
        return Err(io::Error::other("map world wind retention exceeds64MiB"));
    }
    Ok(Some(Arc::new(pack)))
}

fn direction(world: &[[f32; 4]; 4]) -> [f32; 3] {
    std::array::from_fn(|axis| (world[axis][0] * 0.0 - world[axis][1]) + world[axis][2] * 0.0)
}

pub(crate) fn sample(
    cache: &mut Option<super::map_particles::Sampler>,
    pack: &MapWindPack,
    frame: Option<f32>,
    day: f32,
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
    winds: &mut [WorldWind],
) -> io::Result<()> {
    sample_with_position(cache, pack, frame, day, locals, euler, winds, None)
}

pub(crate) fn sample_with_position(
    cache: &mut Option<super::map_particles::Sampler>,
    pack: &MapWindPack,
    frame: Option<f32>,
    day: f32,
    locals: &mut Vec<ssf::TransformChannels>,
    euler: &mut [f32; 3],
    winds: &mut [WorldWind],
    position_before_animation: Option<(usize, [f32; 3])>,
) -> io::Result<()> {
    let Some(animation) = pack.animation.as_ref() else {
        return Ok(());
    };

    let sampled = super::map_particles::sample_pose_with_position(
        cache,
        animation,
        frame,
        day,
        &[],
        locals,
        euler,
        position_before_animation,
    )?;
    for wind in winds {
        if let Some(Some(matrix)) = sampled.matrices.get(wind.node) {
            wind.direction = direction(&matrix.world);
        }
        for scalar in sampled.pose.scalars() {
            if animation.bindings.get(scalar.track).copied().flatten() != Some(wind.node) {
                continue;
            }
            match scalar.type_id {
                301 | 302 => wind.magnitude = scalar.value,
                303 | 304 => wind.randomness = scalar.value,
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/world_wind/tests.rs"]
mod tests;
