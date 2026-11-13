//! Hierarchical visibility of scene objects.
use std::io;

/// Runtime fields, not inferred directly from an authored FSS record.
#[derive(Clone, Copy, Debug)]
pub struct VisibilityNode {
    pub local: f32,

    pub hierarchy_flags: u16,

    pub object_flags: u16,
    pub parent: Option<usize>,
}

impl VisibilityNode {
    pub fn plain_hierarchy() -> Self {
        Self {
            local: 1.0,
            hierarchy_flags: 0x1ff,
            object_flags: 0x10,
            parent: None,
        }
    }
}

/// Type-1 SPF object, any shadow class: the volume and projected shadow
/// branches rejoin the ordinary one, so their visibility fields load the same
/// way. This models visibility fields, not full polygon/texture/task
/// initialization. Type 1 never reads the emitter payload byte.
pub fn load_spf_visibility(
    nodes: &mut [VisibilityNode],
    index: usize,
    authored: &lycoris_formats::ssf::Node<'_>,
    handler: &[Option<usize>],
    mode: crate::transform::ScaleFlagMode,
    max_depth: usize,
) -> io::Result<()> {
    load_object_visibility(nodes, index, authored, handler, mode, max_depth, 0)
}

/// Caller has resolved the volume class through loader state, not flags alone.
pub fn load_volume_visibility(
    nodes: &mut [VisibilityNode],
    index: usize,
    authored: &lycoris_formats::ssf::Node<'_>,
    handler: &[Option<usize>],
    mode: crate::transform::ScaleFlagMode,
    max_depth: usize,
) -> io::Result<()> {
    if authored.volume_shadow_parameters()?.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing volume shadow parameters",
        ));
    }
    load_object_visibility(nodes, index, authored, handler, mode, max_depth, 0)
}

/// The visibility-relevant writes of each object class the scene tree builds
/// from an FSS record. A hierarchical object starts with object flags 0x10,
/// local visibility 1.0, hierarchy flags 0x1ff and no parent; a particle
/// emitter keeps that state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FssVisibilityBranch {
    /// Parent and hierarchy flags only, through the standard parameters:
    /// category 1 type 4, the LOD group category 1 type 7 and the deflector
    /// type 12. Type 5 writes the same two fields directly. Visibility is not
    /// set, so the local visibility and object flags keep constructor values.
    Standard,
    /// Types 6/9: object flags `|= 0x20` for attribute 8, then the standard
    /// parameters and the visibility set from the authored value.
    Plain,
    /// Type 1: every branch joins; the object flags are replaced from the
    /// attributes, and visibility is set before the standard parameters
    /// install the parent.
    Mesh,
    /// Type 8 LOD group member: the same object-flag replacement, but the
    /// standard parameters run before visibility is set, so the new parent is
    /// inherited.
    LodMember,
    /// Type 10 particle emitter: the standard parameters, then object flags
    /// `|= 0x80/0x100/0x200/0x20` for attributes 0x10/0x20/0x40/8. Visibility
    /// is not set: the local visibility stays 1.0 and bit 0x40 is not computed
    /// at load.
    ParticleEmitter,
}

fn fss_visibility_branch(category: u8, node_type: u8) -> Option<FssVisibilityBranch> {
    use FssVisibilityBranch::*;
    Some(match (category, node_type) {
        (1, 4 | 7) | (0 | 2, 5 | 12) => Standard,
        (0 | 2, 6 | 9) => Plain,
        (0 | 2, 1) => Mesh,
        (0 | 2, 8) => LodMember,
        (0 | 2, 10) => ParticleEmitter,
        _ => return None,
    })
}

/// The particle emitter's object-flag additions, as (attribute, flag) pairs.
const EMITTER_OBJECT_FLAGS: [(u32, u16); 4] =
    [(0x10, 0x80), (0x20, 0x100), (0x40, 0x200), (8, 0x20)];

/// The object flags of SPF mesh objects (types 1 and 8), from the authored
/// attributes.
fn mesh_object_flags(authored_flags: u32) -> u16 {
    let mut flags = 0;
    for (source, destination) in [
        (1, 2),
        (0x800, 0x800),
        (0x8000, 0x4000),
        (0x1000, 0x1000),
        (2, 4),
        (0x10, 0x80),
        (0x20, 0x100),
        (0x40, 0x200),
        (8, 0x20),
    ] {
        if authored_flags & source != 0 {
            flags |= destination;
        }
    }
    flags
}

/// The byte a particle emitter tests: `+0x2c` of the payload at package
/// base + record `+0x08` + 0x10 (the chain header skipped). That address is
/// read directly, so this finds the byte by package offset in whichever
/// segment holds it; an address outside every segment reads as zero (the bit
/// stays clear).
#[must_use]
pub fn emitter_payload_byte(
    authored: &lycoris_formats::ssf::Node<'_>,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> u8 {
    let Ok(offset) = authored.segment_offset() else {
        return 0;
    };
    let Some(target) = (offset as usize).checked_add(0x10 + 0x2c) else {
        return 0;
    };
    segments
        .iter()
        .find_map(|segment| {
            target
                .checked_sub(segment.offset)
                .and_then(|relative| segment.data.get(relative))
                .copied()
        })
        .unwrap_or(0)
}

/// Load one FSS object's visibility fields the way the scene tree's branch
/// for its class does. A class with no hierarchical object is refused;
/// callers degrade. `emitter_payload` is
/// [`emitter_payload_byte`] for the record (read only by type 10).
pub fn load_object_visibility(
    nodes: &mut [VisibilityNode],
    index: usize,
    authored: &lycoris_formats::ssf::Node<'_>,
    handler: &[Option<usize>],
    mode: crate::transform::ScaleFlagMode,
    max_depth: usize,
    emitter_payload: u8,
) -> io::Result<()> {
    use FssVisibilityBranch::*;
    let reader = lycoris_formats::reader::Reader::new(authored.data);
    let header = reader.bytes(0, 0x24).map_err(io::Error::other)?;
    let authored_flags = reader.u32(0x1c).map_err(io::Error::other)?;
    let Some(branch) = fss_visibility_branch(header[14], header[15]) else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported FSS visibility branch",
        ));
    };
    let original = *nodes.get(index).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid visibility object index",
        )
    })?;
    let mut loaded = original;
    match branch {
        Standard => {}
        Plain => {
            if authored_flags & 8 != 0 {
                loaded.object_flags |= 0x20;
            }
        }
        Mesh | LodMember => loaded.object_flags = mesh_object_flags(authored_flags),
        ParticleEmitter => {
            for (source, destination) in EMITTER_OBJECT_FLAGS {
                if authored_flags & source != 0 {
                    loaded.object_flags |= destination;
                }
            }
            // A non-zero payload byte +0x2c sets bit 4.
            if emitter_payload != 0 {
                loaded.object_flags |= 4;
            }
        }
    }
    let parent = authored.parent()?;
    if parent >= 0 {
        loaded.parent = *handler.get(parent as usize).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid FSS handler parent index",
            )
        })?;
        if loaded.parent.is_some_and(|parent| parent >= nodes.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid resolved visibility parent",
            ));
        }
    }
    loaded.hierarchy_flags = authored.authored_render_flags()?;
    if matches!(mode, crate::transform::ScaleFlagMode::ForceInherit) {
        loaded.hierarchy_flags |= 0x1c0;
    }

    if matches!(branch, Standard | ParticleEmitter) {
        nodes[index] = loaded;
        return Ok(());
    }
    let local = authored.floats::<1>(0x20)?[0];

    let mesh = branch == Mesh;
    nodes[index] = if mesh {
        VisibilityNode {
            object_flags: loaded.object_flags,
            ..original
        }
    } else {
        loaded
    };
    if let Err(error) = set_local(nodes, index, local, max_depth) {
        nodes[index] = original;
        return Err(error);
    }
    if mesh {
        nodes[index].parent = loaded.parent;
        nodes[index].hierarchy_flags = loaded.hierarchy_flags;
    }
    Ok(())
}

pub fn inherited(nodes: &[VisibilityNode], index: usize, max_depth: usize) -> io::Result<f32> {
    inherited_with_local(nodes, index, max_depth, None)
}

pub fn clone_visibility(
    nodes: &mut [VisibilityNode],
    destination: usize,
    source: usize,
    max_depth: usize,
) -> io::Result<()> {
    let source = *nodes
        .get(source)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid clone source"))?;
    let original = *nodes
        .get(destination)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid clone destination"))?;
    nodes[destination].object_flags |= source.object_flags & 0x20;
    if let Err(error) = set_local(nodes, destination, source.local, max_depth) {
        nodes[destination] = original;
        return Err(error);
    }
    nodes[destination].hierarchy_flags = source.hierarchy_flags;
    nodes[destination].parent = source.parent;
    nodes[destination].object_flags = source.object_flags;
    Ok(())
}

#[allow(clippy::assign_op_pattern)] // Preserve the recovered child * parent operand order.
fn inherited_with_local(
    nodes: &[VisibilityNode],
    index: usize,
    max_depth: usize,
    replacement: Option<f32>,
) -> io::Result<f32> {
    let mut chain = Vec::new();
    let mut current = index;
    loop {
        // A reachable cycle cannot terminate within nodes.len() visits.
        if chain.len() >= max_depth.min(nodes.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "visibility hierarchy cycle or depth limit",
            ));
        }
        let node = nodes.get(current).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid visibility object index",
            )
        })?;
        let local = if chain.is_empty() {
            replacement.unwrap_or(node.local)
        } else {
            node.local
        };
        if !local.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "non-finite visibility",
            ));
        }
        chain.try_reserve(1).map_err(io::Error::other)?;
        chain.push(local);
        if node.hierarchy_flags & 0x200 == 0 {
            break;
        }
        match node.parent {
            Some(parent) => current = parent,
            None => break,
        }
    }
    let mut values = chain.into_iter().rev();
    let mut result = values
        .next()
        .ok_or_else(|| io::Error::other("empty visibility chain"))?;
    for local in values {
        result = local * result;
        if !result.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "visibility product overflow",
            ));
        }
    }
    Ok(result)
}

pub fn set_local(
    nodes: &mut [VisibilityNode],
    index: usize,
    local: f32,
    max_depth: usize,
) -> io::Result<()> {
    let node = nodes.get(index).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid visibility object index",
        )
    })?;
    if !local.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "non-finite visibility",
        ));
    }
    let effective = if node.hierarchy_flags & 0x200 != 0 && node.parent.is_some() {
        local * inherited_with_local(nodes, index, max_depth, Some(local))?
    } else {
        local
    };
    if !effective.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "visibility product overflow",
        ));
    }
    let mut flags = node.object_flags;
    if flags & 0x20 != 0 {
        if effective < 0.5 {
            flags |= 0x40;
        } else {
            flags &= !0x40;
        }
    }
    let node = &mut nodes[index];
    node.local = local;
    node.object_flags = flags;
    Ok(())
}

pub const ZONE_NAME_PREFIX: &[u8] = b"Zone";

pub const ZONE_NAME_LIMIT: usize = 16;

#[must_use]
pub fn zone_membership(name: &[u8], zone: u8) -> Option<bool> {
    if !name.starts_with(ZONE_NAME_PREFIX) {
        return None;
    }
    let mut member = false;
    for index in ZONE_NAME_PREFIX.len()..ZONE_NAME_LIMIT {
        let Some(&byte) = name.get(index) else { break };
        if byte == b'_' || byte == 0 {
            break;
        }
        if byte.wrapping_sub(b'0') == zone {
            member = true;
        }
    }
    Some(member)
}

#[must_use]
pub fn zone_hides(name: &[u8], zone: u8) -> bool {
    zone_membership(name, zone) == Some(false)
}
