//! Hierarchical visibility recovered from USA engine 0x1E0D20..0x1E0E1C.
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

/// Type-1 SPF object, any shadow class: CreateTree's volume (USA 23AB44) and
/// projected (23AC98) branches rejoin the ordinary one at 23ADC0, so their
/// visibility fields load the same way. This models visibility fields, not
/// full polygon/texture/task initialization. Type 1 never reads the emitter
/// payload byte.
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

/// The visibility-relevant writes of each object class CSsfHandler::CreateTree
/// (USA 23A480) builds from an FSS record. Constructor state is
/// CHierarchicalObject's (1CEFF0): `+0x6c` 0x10, `+0x200` 1.0, `+0x20c`
/// 0x1ff, no parent; CParticleEmitter's constructor (1FF570) keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FssVisibilityBranch {
    /// Parent `+0x208` and hierarchy flags `+0x20c` only, through
    /// SetStandardParameter (2328A0): category 1 type 4 (23A7CC), the
    /// CLodGroup category 1 type 7 (23A854) and the deflector type 12
    /// (23C6C8). Type 5 (23BF40..23BFD0) writes the same two fields directly.
    /// No SetVisibility, so `+0x200` and `+0x6c` keep constructor values.
    Standard,
    /// Types 6/9 (23BFF8): `+0x6c |= 0x20` for attribute 8 (23C044), then
    /// SetStandardParameter (23C080) and SetVisibility(+0x20) (23C094).
    Plain,
    /// Type 1 (23AB20): every branch joins 23ADC0; `+0x6c` is replaced from
    /// the attributes (23B000..23B218), and SetVisibility (23B354) runs
    /// before SetStandardParameter (23B36C) installs the parent.
    Mesh,
    /// Type 8 CLodGroup member (23B3A8): the same `+0x6c` replacement
    /// (23B478..23B694), but SetStandardParameter (23B868) runs before
    /// SetVisibility (23B874), so the new parent is inherited.
    LodMember,
    /// Type 10 CParticleEmitter (23C0C8): SetStandardParameter (23C124),
    /// then `+0x6c |= 0x80/0x100/0x200/0x20` for attributes
    /// 0x10/0x20/0x40/8 (23C12C..23C20C). No SetVisibility: `+0x200` stays
    /// 1.0 and bit 0x40 is not computed at load.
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

/// CreateTree's particle-emitter `+0x6c` additions (USA 23C12C..23C20C).
const EMITTER_OBJECT_FLAGS: [(u32, u16); 4] =
    [(0x10, 0x80), (0x20, 0x100), (0x40, 0x200), (8, 0x20)];

/// CreateTree's `+0x6c` replacement for SPF mesh objects (type 1 USA
/// 23B000..23B218, type 8 23B478..23B694).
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

/// The byte CreateTree's particle-emitter arm tests at USA 23C210: `+0x2c`
/// of the payload at package base + record `+0x08` + 0x10 (23C0EC..23C0F8,
/// the chain header skipped). Retail reads that address directly, so this
/// finds the byte by package offset in whichever segment holds it; an
/// address outside every segment reads as zero (the bit stays clear).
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

/// Load one FSS object's visibility fields the way CreateTree's branch for
/// its class does. A class CreateTree builds no hierarchical object for is
/// refused; callers degrade. `emitter_payload` is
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
            // 23C210..23C230: payload byte +0x2c non-zero sets bit 4.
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
