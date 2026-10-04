use super::RetainedShadow;
use std::io;

pub(super) fn admissions(
    segments: &[lycoris_formats::chain::Segment<'_>],
    placement: Option<&super::LivePlacement<'_>>,
) -> io::Result<
    std::collections::BTreeMap<(usize, usize), lycoris_engine::animation_shadow::ShadowObject>,
> {
    use lycoris_engine::animation_shadow::{ShadowAdmission, ShadowClass, shadow_class};
    let publication = placement.and_then(|placement| placement.pose.shadow_publication());
    let mut objects = std::collections::BTreeMap::new();
    for (tree_segment, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = lycoris_formats::ssf::parse(segment, 65_536, 65_536)?;
        let mut admission = ShadowAdmission::default();
        let mut commands = tree.commands.iter().peekable();
        let mut group_volume = false;
        for (index, node) in tree.nodes.iter().enumerate() {
            while commands
                .peek()
                .is_some_and(|command| command.offset < node.offset)
            {
                let command = commands.next().unwrap();
                if command.opcode == 11 {
                    let word = command
                        .payload
                        .get(..4)
                        .ok_or_else(|| io::Error::other("short FSS shadow-group word"))?;
                    group_volume = u32::from_le_bytes(word.try_into().unwrap()) != 0;
                }
            }
            if !matches!(node.category(), 0 | 2) {
                continue;
            }
            let object = if let Some(publication) = publication {
                publication
                    .objects
                    .iter()
                    .find(|object| object.tree_offset == segment.offset && object.node == index)
                    .copied()
            } else {
                let class = shadow_class(node.node_type(), node.attributes()?, false);
                (class != ShadowClass::Ordinary)
                    .then(|| admission.admit(segment.offset, index, class, group_volume))
            };
            if let Some(object) = object {
                objects.insert((tree_segment, index), object);
            } else if node.shadow_flags()? != 0 && node.node_type() == 1 {
                return Err(io::Error::other(
                    "live shadow mesh has no retained CreateTree class",
                ));
            }
        }
    }
    Ok(objects)
}

/// Called within one package build. Attachment indices must never be compared
/// across packages: separate actor instances can share every authored index.
pub(super) fn retain_record(
    shadows: &mut Vec<RetainedShadow>,
    centers: &mut Vec<[f32; 3]>,
    mut record: RetainedShadow,
    center: [f32; 3],
    max_triangles: usize,
) -> io::Result<()> {
    if shadows.len() != centers.len() || !record.vertices.len().is_multiple_of(3) {
        return Err(io::Error::other(
            "shadow object record layout is inconsistent",
        ));
    }
    let existing = record.attachment.and_then(|attachment| {
        shadows.iter().position(|object| {
            object.attachment == Some(attachment) && object.mesh_segment == record.mesh_segment
        })
    });
    let previous = existing.map_or(0, |index| shadows[index].vertices.len());
    let corners = previous
        .checked_add(record.vertices.len())
        .ok_or_else(|| io::Error::other("shadow object corner count overflow"))?;
    if corners / 3 > max_triangles {
        return Err(io::Error::other("shadow object triangle budget exceeded"));
    }
    if let Some(index) = existing {
        let object = &mut shadows[index];
        object
            .vertices
            .try_reserve(record.vertices.len())
            .map_err(io::Error::other)?;
        // Keep every authored triangle, including overlapping records. They
        // increment the same stencil before its single resolve.
        object.vertices.append(&mut record.vertices);
        object.records.append(&mut record.records);
    } else {
        shadows.try_reserve(1).map_err(io::Error::other)?;
        centers.try_reserve(1).map_err(io::Error::other)?;
        shadows.push(record);
        centers.push(center);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/scene_shadow_objects/tests.rs"]
mod tests;
