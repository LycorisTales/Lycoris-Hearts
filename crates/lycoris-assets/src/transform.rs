//! Engine matrix construction using host f32; no quaternion normalization.
use crate::skin::MatrixRows;
use lycoris_formats::ssf::TransformChannels;
use std::io;

pub use lycoris_core::frustum::bounding_radius_scale;

pub const INHERIT_SCALE_FLAGS: u16 = 0x01c0;

pub const CONSTRUCTED_OBJECT_FLAGS: u16 = 0x01ff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleFlagMode {
    /// `+0x9E` set: the node's authored word reaches `+0x20C` unchanged.
    Authored,

    ForceInherit,
}

impl ScaleFlagMode {
    pub fn effective_flags(self, authored: u16) -> u16 {
        match self {
            Self::Authored => authored,
            Self::ForceInherit => authored | INHERIT_SCALE_FLAGS,
        }
    }

    pub fn inherits_parent_scale(self, authored: u16) -> bool {
        self.effective_flags(authored) & INHERIT_SCALE_FLAGS != 0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NodeMatrices {
    /// Children inherit this matrix, excluding this node's pivot.
    pub base: MatrixRows,
    pub world: MatrixRows,
}

/// The local or pivot channels CSsfHandler::CreateTree leaves on the object
/// it creates for one node. The CLight branch (type 2, USA 23B8B0..23BC64)
/// copies position, posture, pivot position and pivot posture, but unlike
/// SetStandardParameter (2328A0) it never calls SetScale or writes the pivot
/// scale +0x1F0, so a light keeps the constructor's unit scale whatever the
/// tree authors. A scaled light would otherwise scale its cached +0x250
/// direction and widen every spot cone (GetSpotIntension 1DD0E0).
pub fn created_transform(node_type: u8, authored: TransformChannels) -> TransformChannels {
    match node_type {
        5 => TransformChannels {
            rotation: [0.0, 0.0, 0.0, 1.0],
            position: [0.0; 3],
            scale: [1.0; 3],
        },
        2 => TransformChannels {
            scale: [1.0; 3],
            ..authored
        },
        _ => authored,
    }
}

/// CSsfHandler::CreateTree's position rule for a CLodGroup and its
/// CLodObject members (USA 23B7C8..23B868):
/// - a type-8 member is first SetPosition'd to its authored `+0x34`; while
///   its parent's `+0x210` is still 0 the parent absorbs that position
///   (CLodGroup::AbsorbPosition 1E6C10: `+0x20 += p`, `+0x210 = 1`), so the
///   group carries its first member's offset in node order;
/// - the member's `+0x820` is then its own authored position, and
///   SetStandardParameter's SetPosition stores `+0x20 = p - +0x820`
///   (CLodObject::SetPosition 23F810/23FBE0): every member sits at the
///   group's origin, whatever position it was authored at.
///
/// Later SetPosition writes (animation channels) keep the same rule: a member
/// subtracts its authored position from the value, and a group's write
/// replaces `+0x20`, absorbed offset included (CBaseObject::SetPosition).
/// On the USA disc only maps 20 and 940 have groups; 940's two members are
/// authored 3,100 units apart and both draw at the first one's spot.
/// Only a CLodGroup parent absorbs here: the native check reads `+0x210` of
/// any parent, a field no other class's member ever reaches on the disc.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LodPlacement {
    None,
    /// A CLodObject (category 0/2, type 8).
    Member,
    /// A CLodGroup and the authored position of its first member.
    Group([f32; 3]),
}

impl LodPlacement {
    pub fn of(tree: &lycoris_formats::ssf::Tree<'_>, index: usize) -> io::Result<Self> {
        let Some(node) = tree.nodes.get(index) else {
            return Ok(Self::None);
        };
        if is_lod_member(node.category(), node.node_type()) {
            return Ok(Self::Member);
        }
        if (node.category(), node.node_type()) != (1, 7) {
            return Ok(Self::None);
        }
        for member in &tree.nodes {
            if is_lod_member(member.category(), member.node_type())
                && usize::try_from(member.parent()?).ok() == Some(index)
            {
                return Ok(Self::Group(member.local_transform()?.position));
            }
        }
        Ok(Self::None)
    }

    /// The node's local channels from `authored` (as CreateTree reads them),
    /// with `pose` writing any later channels on top.
    pub fn apply(
        self,
        authored: TransformChannels,
        pose: impl FnOnce(TransformChannels) -> TransformChannels,
    ) -> TransformChannels {
        match self {
            Self::None => pose(authored),
            Self::Member => {
                let mut posed = pose(authored);
                for (value, own) in posed.position.iter_mut().zip(authored.position) {
                    *value -= own;
                }
                posed
            }
            Self::Group(absorbed) => {
                let mut created = authored;
                for (value, offset) in created.position.iter_mut().zip(absorbed) {
                    *value += offset;
                }
                pose(created)
            }
        }
    }
}

fn is_lod_member(category: u8, node_type: u8) -> bool {
    matches!(category, 0 | 2) && node_type == 8
}

/// [`created_transform`] of the node's authored local channels, with the
/// [`LodPlacement`] rule.
pub fn created_local_transform(
    tree: &lycoris_formats::ssf::Tree<'_>,
    index: usize,
) -> io::Result<TransformChannels> {
    let node = tree
        .nodes
        .get(index)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "FSS node out of range"))?;
    Ok(LodPlacement::of(tree, index)?.apply(
        created_transform(node.node_type(), node.local_transform()?),
        |local| local,
    ))
}

/// CSsfHandler::CreateTree USA 23A854 gives a CLodGroup (category 1,
/// type 7) SetStandardParameter, and 23EA40 sends its members (type 8)
/// through the type-1 mesh path. Type 12 (23C648) builds a
/// CParticleDeflectorSphere through SetStandardParameter; its MakeMatrix is
/// CHierarchicalObject's own (vtable +0x60, 1CEAF0). So do a CProjector
/// (type 0x14, 23D248; vtable 152330 +0x60 = 1CEAF0) and a CProjectBox
/// (type 0x15, 23D308; vtable 152CF0 +0x60 = 1CEAF0).
pub fn composes_hierarchy_matrix(category: u8, node_type: u8) -> bool {
    matches!(
        (category, node_type),
        (0 | 2, 1 | 5 | 6 | 8 | 9 | 10 | 12 | 0x14 | 0x15) | (1, 4 | 7)
    )
}

/// Evaluate the recovered standard FSS hierarchy objects. Entries for other
/// object kinds remain absent; a standard child of an unresolved object fails.
/// Category-3 roots use caller-supplied runtime state, never authored zero fields.
///
/// The visited classes are exactly [`composes_hierarchy_matrix`]'s.
pub fn evaluate_tree(
    tree: &lycoris_formats::ssf::Tree<'_>,
    runtime_root: NodeMatrices,
    mode: ScaleFlagMode,
    max_nodes: usize,
) -> io::Result<Vec<Option<NodeMatrices>>> {
    if tree.nodes.len() > max_nodes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "hierarchy node budget exceeded",
        ));
    }
    let hierarchy = tree.hierarchy()?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(tree.nodes.len())
        .map_err(io::Error::other)?;
    result.resize(tree.nodes.len(), None);
    for index in hierarchy.order {
        let node = &tree.nodes[index];
        if node.category() == 3 {
            result[index] = Some(runtime_root);
            continue;
        }
        if !composes_hierarchy_matrix(node.category(), node.node_type()) {
            continue;
        }
        let parent = match hierarchy.parents[index] {
            Some(parent) => Some(
                result[parent]
                    .as_ref()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!("node {index} has unresolved hierarchy parent {parent}"),
                        )
                    })?
                    .base,
            ),
            None => None,
        };
        result[index] = Some(
            compose_node(
                created_local_transform(tree, index)?,
                created_transform(node.node_type(), node.pivot_transform()?),
                parent.as_ref(),
                node.authored_render_flags()?,
                mode,
            )
            .map_err(|error| io::Error::new(error.kind(), format!("node {index}: {error}")))?,
        );
    }
    Ok(result)
}

#[track_caller]
pub fn compose_node(
    local: TransformChannels,
    pivot: TransformChannels,
    parent_base: Option<&MatrixRows>,
    authored_flags: u16,
    mode: ScaleFlagMode,
) -> io::Result<NodeMatrices> {
    let local_rows = quaternion_translation_rows(local.rotation, local.position);
    let mut base = parent_base.map_or(local_rows, |parent| multiply_rows(parent, &local_rows));
    for row in base.iter_mut().take(3) {
        for (value, scale) in row.iter_mut().zip(local.scale) {
            *value *= scale;
        }
    }
    let flags = mode.effective_flags(authored_flags);
    if parent_base.is_some() && flags & INHERIT_SCALE_FLAGS == 0 {
        for column in 0..3 {
            let mut square = base[0][column] * base[0][column];
            square += base[1][column] * base[1][column];
            square += base[2][column] * base[2][column];
            if square == 0.
                && base[..3]
                    .iter()
                    .all(|row| row[column].to_bits() & 0x7fff_ffff == 0)
                && local.scale[column].is_finite()
            {
                // USA VU106: RSQRT(1,+0) saturates Q to positive finite
                // MAX; MULq preserves each exact signed zero. The CPU then
                // reapplies local scale at1CEC50..58. Do not admit nonzero
                // columns whose square merely underflowed on the host.
                for row in base.iter_mut().take(3) {
                    row[column] *= local.scale[column];
                }
                continue;
            }
            if square <= 0. || !square.is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "degenerate VU column normalization requires exceptional-float semantics; compose_caller={}; column={column}; square={square:?} square_bits={:#010x}; authored_flags={authored_flags:#06x} effective_flags={flags:#06x} mode={mode:?}; local={local:?}; local_scale_bits={:08x?} local_rotation_bits={:08x?} local_position_bits={:08x?}; pivot={pivot:?}; parent_rows={parent_base:?}; parent_bits={:08x?}; base_rows={base:?}; failing_column_bits={:08x?}",
                        std::panic::Location::caller(),
                        square.to_bits(),
                        local.scale.map(f32::to_bits),
                        local.rotation.map(f32::to_bits),
                        local.position.map(f32::to_bits),
                        parent_base
                            .copied()
                            .map(|rows| rows.map(|row| row.map(f32::to_bits))),
                        [base[0][column], base[1][column], base[2][column]].map(f32::to_bits),
                    ),
                ));
            }
            let reciprocal = 1. / square.sqrt();
            for row in base.iter_mut().take(3) {
                row[column] *= reciprocal;
                row[column] *= local.scale[column];
            }
        }
    }
    base[3] = [0., 0., 0., 1.];
    let world = multiply_rows(&base, &pivot_matrix(pivot));
    Ok(NodeMatrices { base, world })
}

pub fn quaternion_from_rows(m: &MatrixRows) -> io::Result<[f32; 4]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "invalid matrix-to-quaternion input",
        )
    };
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return Err(invalid());
    }
    let trace = m[3][3] + (m[2][2] + (m[0][0] + m[1][1]));
    let mut q = [0.; 4];
    if trace >= 1. {
        let span = 2. * trace.sqrt();
        let inverse = 1. / span;
        q[3] = 0.25 * span;
        q[0] = inverse * (m[1][2] - m[2][1]);
        q[1] = inverse * (m[2][0] - m[0][2]);
        q[2] = inverse * (m[0][1] - m[1][0]);
    } else {
        let mut i = if m[0][0] > m[1][1] { 0 } else { 1 };
        if m[2][2] > m[i][i] {
            i = 2;
        }
        let j = (i + 1) % 3;
        let k = (j + 1) % 3;
        let span = 2. * (1. + ((m[i][i] - m[j][j]) - m[k][k])).sqrt();
        let inverse = 1. / span;
        q[i] = 0.25 * span;
        q[j] = inverse * (m[i][j] + m[j][i]);
        q[k] = inverse * (m[i][k] + m[k][i]);
        q[3] = inverse * (m[j][k] - m[k][j]);
    }
    if !q.into_iter().all(f32::is_finite) {
        return Err(invalid());
    }
    Ok(q)
}

pub fn quaternion_translation_rows(q: [f32; 4], position: [f32; 3]) -> MatrixRows {
    let square = q.map(|v| v * v);
    let twice_square = square.map(|v| v + v);
    let twice = q.map(|v| v + v);
    let x = q.map(|v| v * twice[0]);
    let w = q.map(|v| v * twice[3]);
    let y = q.map(|v| v * twice[1]);
    let z = q.map(|v| v * twice[2]);
    [
        [
            (1. - twice_square[1]) - twice_square[2],
            x[1] + w[2],
            x[2] - w[1],
            position[0],
        ],
        [
            y[0] - w[2],
            (1. - twice_square[0]) - twice_square[2],
            y[2] + x[3],
            position[1],
        ],
        [
            z[0] + w[1],
            z[1] - x[3],
            (1. - twice_square[0]) - twice_square[1],
            position[2],
        ],
        [0., 0., 0., 1.],
    ]
}

pub fn pivot_matrix(channels: TransformChannels) -> MatrixRows {
    let rows = quaternion_translation_rows(channels.rotation, channels.position);
    let scale = [
        [channels.scale[0], 0., 0., 0.],
        [0., channels.scale[1], 0., 0.],
        [0., 0., channels.scale[2], 0.],
        [0., 0., 0., 1.],
    ];
    // Match the full product instead of dropping zero terms (which changes
    // nonfinite propagation and can alter signed zero).
    multiply_rows(&rows, &scale)
}

pub fn multiply_rows(left: &MatrixRows, right: &MatrixRows) -> MatrixRows {
    let mut result = [[0.; 4]; 4];
    for (row, output) in result.iter_mut().enumerate() {
        for (column, value) in output.iter_mut().enumerate() {
            let mut acc = right[0][column] * left[row][0];
            acc += right[1][column] * left[row][1];
            acc += right[2][column] * left[row][2];
            *value = acc + right[3][column] * left[row][3];
        }
    }
    result
}
/// Explicit translated runtime root, with identity rotation/scale and no pivot.
pub fn translated_root(position: [f32; 3]) -> std::io::Result<NodeMatrices> {
    if !position.iter().all(|v| v.is_finite()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "nonfinite root position",
        ));
    }
    let matrix = [
        [1., 0., 0., position[0]],
        [0., 1., 0., position[1]],
        [0., 0., 1., position[2]],
        [0., 0., 0., 1.],
    ];
    Ok(NodeMatrices {
        base: matrix,
        world: matrix,
    })
}
