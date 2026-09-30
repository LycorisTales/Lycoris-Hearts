use lycoris_formats::physique::MorphDelta;
use lycoris_formats::{chain, model, physique, ssf};
use std::io;

pub const FACE_CHANNELS: usize = 16;

pub const MAX_RECORD_CHANNEL: u8 = 16;

#[must_use]
pub fn channel_for_morph_id(id: u32) -> Option<usize> {
    let channel = usize::try_from(id).ok()?.checked_add(1)?;
    (channel < FACE_CHANNELS).then_some(channel)
}

/// The inverse: which morph id channel `channel` addresses, if any.
#[must_use]
pub fn morph_id_for_channel(channel: usize) -> Option<u32> {
    u32::try_from(channel.checked_sub(1)?).ok()
}

// ---------------------------------------------------------------------------
// The bind scope
// ---------------------------------------------------------------------------

pub const FACE_MORPH_NODE: &[u8] = b"MorphObject";

pub const FACE_NODE_NAME_BYTES: usize = 16;

#[must_use]
pub fn face_node_name_matches(candidate: &[u8], name: &[u8]) -> bool {
    for index in 0..FACE_NODE_NAME_BYTES {
        let left = candidate.get(index).copied().unwrap_or(0);
        let right = name.get(index).copied().unwrap_or(0);
        if left != right {
            return false;
        }
        if left == 0 {
            return true;
        }
    }
    true
}

#[must_use]
pub fn face_bind_node(tree: &ssf::Tree<'_>) -> Option<usize> {
    tree.nodes.iter().position(|node| {
        node.name
            .is_some_and(|candidate| face_node_name_matches(candidate, FACE_MORPH_NODE))
    })
}

pub fn face_morph_ids(
    package: &[u8],
    segment_limit: usize,
    node_limit: usize,
    command_limit: usize,
) -> io::Result<Vec<u32>> {
    let segments = chain::segments(package, segment_limit)?;
    let limits = physique::ModifierLimits::default();
    let mut ids = Vec::new();
    for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let Ok(tree) = ssf::parse(fss, node_limit, command_limit) else {
            continue;
        };
        let Some(object) = face_bind_node(&tree) else {
            continue;
        };
        let Ok(nodes) = model::modifier_nodes(&tree) else {
            continue;
        };
        for node in nodes {
            if node.node_type != physique::NODE_MORPH || node.mesh_node != Some(object) {
                continue;
            }
            let offset = node.segment_offset as usize;
            let Some(segment) = segments.iter().find(|segment| segment.offset == offset) else {
                continue;
            };
            if segment.magic != *b"IDOM" {
                continue;
            }
            if let Ok(model::Modifier::Morph(target)) =
                model::parse_modifier(node.node_type, segment, limits)
                && !ids.contains(&target.id)
            {
                ids.try_reserve(1).map_err(io::Error::other)?;
                ids.push(target.id);
            }
        }

        return Ok(ids);
    }
    Ok(ids)
}

// ---------------------------------------------------------------------------
// The apply law
// ---------------------------------------------------------------------------

#[must_use]
pub fn clamp_weight(weight: f32, low: f32, high: f32) -> f32 {
    let capped = if weight < high { weight } else { high };
    if capped > low { capped } else { low }
}

pub const MORPH_EPSILON: f32 = f32::from_bits(0x3727_c5ac);

/// Whether this clamped weight leaves the target contributing nothing.
#[must_use]
pub fn morph_is_inactive(clamped: f32) -> bool {
    clamped.abs() < MORPH_EPSILON
}

pub fn apply_morph(
    positions: &mut [[f32; 3]],
    normals: &mut [[f32; 3]],
    deltas: &[MorphDelta],
    weight: f32,
) -> MorphApplication {
    let mut applied = 0u32;
    let mut refused = 0u32;
    for delta in deltas {
        let Some(index) = morph_vertex_index(delta.vertex, positions.len()) else {
            refused = refused.saturating_add(1);
            continue;
        };
        let Some(position) = positions.get_mut(index) else {
            refused = refused.saturating_add(1);
            continue;
        };
        for axis in 0..3 {
            if let (Some(lane), Some(step)) = (position.get_mut(axis), delta.position.get(axis)) {
                *lane += step * weight;
            }
        }
        if let Some(normal) = normals.get_mut(index) {
            let mut blended = [0.0f32; 3];
            for axis in 0..3 {
                if let (Some(out), Some(lane), Some(step)) = (
                    blended.get_mut(axis),
                    normal.get(axis),
                    delta.normal.get(axis),
                ) {
                    *out = lane + step * weight;
                }
            }
            let length = blended.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
            if length > NORMALISE_EPSILON {
                for axis in 0..3 {
                    if let (Some(out), Some(lane)) = (normal.get_mut(axis), blended.get(axis)) {
                        *out = lane / length;
                    }
                }
            } else {
                *normal = blended;
            }
        }
        applied = applied.saturating_add(1);
    }
    MorphApplication { applied, refused }
}

#[must_use]
pub fn morph_vertex_index(vertex: u32, count: usize) -> Option<usize> {
    let signed = vertex as i32;
    let resolved = if signed < 0 {
        i64::from(signed) + i64::try_from(count).ok()?
    } else {
        i64::from(signed)
    };
    let index = usize::try_from(resolved).ok()?;
    (index < count).then_some(index)
}

/// The guard the legacy transcription uses before dividing by the blended
/// normal's length (`lycoris_model.py` `apply_morph`, `where=length > 1e-12`).
/// A degenerate normal keeps its unnormalised sum rather than becoming NaN.
pub const NORMALISE_EPSILON: f32 = 1e-12;

/// What one [`apply_morph`] call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MorphApplication {
    pub applied: u32,
    /// Entries whose `w` vertex index was outside the stream.
    pub refused: u32,
}

impl MorphApplication {
    pub fn add(&mut self, other: Self) {
        self.applied = self.applied.saturating_add(other.applied);
        self.refused = self.refused.saturating_add(other.refused);
    }
}
