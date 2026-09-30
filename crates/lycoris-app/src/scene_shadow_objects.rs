use super::RetainedShadow;
use std::io;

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
