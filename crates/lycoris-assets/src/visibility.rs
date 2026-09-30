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

pub fn load_plain_hierarchy(
    nodes: &mut [VisibilityNode],
    index: usize,
    authored: &lycoris_formats::ssf::Node<'_>,
    handler: &[Option<usize>],
    mode: crate::transform::ScaleFlagMode,
    max_depth: usize,
) -> io::Result<()> {
    load_fss_visibility(
        nodes,
        index,
        authored,
        handler,
        mode,
        max_depth,
        FssVisibilityKind::Plain,
    )
}

/// Ordinary SPF branch only, excluding projected/volume shadow classes.
/// This models visibility fields, not full polygon/texture/task initialization.
pub fn load_spf_visibility(
    nodes: &mut [VisibilityNode],
    index: usize,
    authored: &lycoris_formats::ssf::Node<'_>,
    handler: &[Option<usize>],
    mode: crate::transform::ScaleFlagMode,
    max_depth: usize,
) -> io::Result<()> {
    load_fss_visibility(
        nodes,
        index,
        authored,
        handler,
        mode,
        max_depth,
        FssVisibilityKind::Spf,
    )
}

#[derive(Clone, Copy)]
enum FssVisibilityKind {
    Plain,
    Spf,
    Volume,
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
    load_fss_visibility(
        nodes,
        index,
        authored,
        handler,
        mode,
        max_depth,
        FssVisibilityKind::Volume,
    )
}

fn load_fss_visibility(
    nodes: &mut [VisibilityNode],
    index: usize,
    authored: &lycoris_formats::ssf::Node<'_>,
    handler: &[Option<usize>],
    mode: crate::transform::ScaleFlagMode,
    max_depth: usize,
    kind: FssVisibilityKind,
) -> io::Result<()> {
    let spf = !matches!(kind, FssVisibilityKind::Plain);
    let reader = lycoris_formats::reader::Reader::new(authored.data);
    let header = reader.bytes(0, 0x24).map_err(io::Error::other)?;
    let authored_flags = reader.u32(0x1c).map_err(io::Error::other)?;
    let category_one_hierarchy = !spf && header[14] == 1 && header[15] == 4;
    if !category_one_hierarchy
        && (!matches!(header[14], 0 | 2)
            || if spf {
                header[15] != 1
                    || (matches!(kind, FssVisibilityKind::Spf) && authored_flags & 0x4080 != 0)
            } else {
                !matches!(header[15], 6 | 9)
            })
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported FSS visibility branch",
        ));
    }
    let original = *nodes.get(index).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid visibility object index",
        )
    })?;
    let mut loaded = original;
    if spf {
        loaded.object_flags = 0;
        for (source, destination) in [
            (1, 2),
            (0x800, 0x800),
            (0x8000, 0x4000),
            (0x1000, 0x1000),
            (2, 4),
            (0x10, 0x80),
            (0x20, 0x100),
            (0x40, 0x200),
        ] {
            if authored_flags & source != 0 {
                loaded.object_flags |= destination;
            }
        }
    }

    if !category_one_hierarchy && authored_flags & 8 != 0 {
        loaded.object_flags |= 0x20;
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

    if category_one_hierarchy {
        nodes[index] = loaded;
        return Ok(());
    }
    let local = authored.floats::<1>(0x20)?[0];

    nodes[index] = if spf {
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
    if spf {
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
