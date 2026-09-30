use crate::pose::ScenePose;
use lycoris_formats::{chain::Segment, fps, model, physique, ssf, vif};
use std::io;

pub fn shifted(value: f32, shift: f32, unsigned: bool) -> io::Result<f32> {
    if !value.is_finite() || !shift.is_finite() {
        return Err(io::Error::other(
            "uv shift modifier0x00280 d20: nonfinite UV lane",
        ));
    }
    let packed = (value * fps::UV_DIVISOR) as i32 as u16;
    let moved = f32::from(packed) / fps::UV_DIVISOR + shift;
    let repacked = (moved * fps::UV_DIVISOR) as i32 as u16;
    Ok(if unsigned {
        f32::from(repacked)
    } else {
        f32::from(repacked as i16)
    } / fps::UV_DIVISOR)
}

#[allow(clippy::too_many_arguments)]
pub fn apply(
    tree: &ssf::Tree<'_>,
    hierarchy: &ssf::Hierarchy,
    segments: &[Segment<'_>],
    node: usize,
    pose: &ScenePose,
    mesh_segment: &Segment<'_>,
    prepared: &mut model::Prepared<'_>,
) -> io::Result<()> {
    if !tree.nodes.iter().enumerate().any(|(child, candidate)| {
        candidate.node_type() == 0x44
            && hierarchy.parents.get(child).copied().flatten() == Some(node)
    }) {
        return Ok(());
    }
    let records = fps::records(mesh_segment, 65536)?;
    let mut targeted = false;
    for (child, candidate) in tree.nodes.iter().enumerate() {
        if candidate.node_type() != 0x44
            || hierarchy.parents.get(child).copied().flatten() != Some(node)
        {
            continue;
        }
        let Some(index) = candidate.referenced_segment(segments)? else {
            continue;
        };
        let modifier = physique::parse_rgba(&segments[index], physique::ModifierLimits::default())?;

        if modifier.initial[3].to_bits() == 2 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "prepare modifier0x00280 ec4: camera-driven UV modifier requires live camera",
            ));
        }
        let mut shift = [modifier.initial[0], modifier.initial[1]];
        if !targeted {
            for (lane, value) in pose.node(node).uv_modifier.iter().enumerate() {
                if let Some(value) = value {
                    shift[lane] = *value;
                }
            }
            targeted = true;
        }
        let selected = modifier.selection.selected()?;
        let blocks = modifier.blocks(physique::ModifierLimits::default())?;
        for (record_index, block) in selected.into_iter().zip(blocks) {
            let record = records
                .get(record_index)
                .ok_or_else(|| io::Error::other("UV modifier record outside FPS"))?;
            let Some(packet) = record.packets[2]
                .map(|at| vif::unpack(mesh_segment.data, at))
                .transpose()?
                .flatten()
            else {
                continue;
            };
            if packet.bits != 16 || packet.components != 2 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "uv shift modifier0x00280 d50 requires packed V2-16 UVs",
                ));
            }
            let mesh = prepared
                .meshes
                .get_mut(record_index)
                .ok_or_else(|| io::Error::other("UV modifier mesh outside FPS"))?;
            let Some(uvs) = mesh.geometry.uvs.as_mut() else {
                continue;
            };
            let indices = block
                .payload
                .get(..block.count as usize)
                .ok_or_else(|| io::Error::other("UV modifier vertex list is short"))?;
            for &index in indices {
                let uv = uvs
                    .get_mut(usize::from(index))
                    .ok_or_else(|| io::Error::other("UV modifier vertex outside UV storage"))?;
                for lane in 0..2 {
                    uv[lane] = shifted(uv[lane], shift[lane], packet.unsigned)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/uv_modifier/tests.rs"]
mod tests;
