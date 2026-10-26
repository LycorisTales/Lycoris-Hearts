use lycoris_assets::{assembly::AttachmentSource, skin::MatrixRows};
use lycoris_formats::{chain::Segment, physique, ssf};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Which `CStModifier` produced a block. Both share PrepareModifier and the
/// ApplyModifier walk; only their VU0 program-1 routine differs (Reflect
/// `vcallms 0x76`, Refract `vcallms 0xb6` with vf29.x = the coefficient).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CameraUvKind {
    Reflect,
    Refract { coefficient: f32 },
}

/// One selected record's (index, group) pairs from one camera-UV modifier.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraUvBlock {
    pub kind: CameraUvKind,
    /// Payload `+0x0C`: PrepareModifier multiplies the basis by `m_mPoleMatrix`.
    pub pole: bool,
    pub pairs: Vec<[u8; 2]>,
}

impl CameraUvBlock {
    #[must_use]
    pub fn reflect(pairs: Vec<[u8; 2]>) -> Self {
        Self {
            kind: CameraUvKind::Reflect,
            pole: false,
            pairs,
        }
    }
}

fn block_pairs(block: &physique::ModifierBlock<'_>) -> io::Result<Vec<[u8; 2]>> {
    let count = usize::try_from(block.count).map_err(io::Error::other)?;
    let bytes = block
        .payload
        .get(
            ..count
                .checked_mul(2)
                .ok_or_else(|| invalid("camera UV pair overflow"))?,
        )
        .ok_or_else(|| invalid("camera UV pair list is short"))?;
    let mut pairs = Vec::new();
    pairs.try_reserve(count).map_err(io::Error::other)?;
    pairs.extend(bytes.chunks_exact(2).map(|pair| [pair[0], pair[1]]));
    Ok(pairs)
}

pub fn record_blocks(
    segments: &[Segment<'_>],
    attachment: AttachmentSource,
    record: usize,
) -> io::Result<Vec<CameraUvBlock>> {
    let fss = segments
        .get(attachment.tree_segment)
        .ok_or_else(|| invalid("reflect tree outside package"))?;
    let tree = ssf::parse(fss, 65536, 65536)?;
    let source = tree.spf_attachment_source(attachment.node)?;
    let hierarchy = tree.hierarchy()?;
    let limits = physique::ModifierLimits::default();
    let mut blocks = Vec::new();
    for (child, node) in tree.nodes.iter().enumerate() {
        if hierarchy.parents.get(child).copied().flatten() != Some(source)
            || !matches!(
                node.node_type(),
                physique::NODE_REFLECT | physique::NODE_REFRACT
            )
        {
            continue;
        }
        let target = node
            .referenced_segment(segments)?
            .ok_or_else(|| invalid("camera UV attachment missing"))?;
        let segment = segments
            .get(target)
            .ok_or_else(|| invalid("camera UV segment missing"))?;
        let (kind, pole, selected, list) = if node.node_type() == physique::NODE_REFLECT {
            let modifier = physique::parse_reflect(segment, limits)?;
            (
                CameraUvKind::Reflect,
                modifier.unknown_0c != 0,
                modifier.selection.selected()?,
                modifier.blocks(limits)?,
            )
        } else {
            let modifier = physique::parse_refract(segment, limits)?;
            (
                CameraUvKind::Refract {
                    coefficient: modifier.coefficient,
                },
                modifier.pole != 0,
                modifier.selection.selected()?,
                modifier.blocks(limits)?,
            )
        };
        for (selected, block) in selected.into_iter().zip(list) {
            if selected != record {
                continue;
            }
            blocks.push(CameraUvBlock {
                kind,
                pole,
                pairs: block_pairs(&block)?,
            });
        }
    }
    Ok(blocks)
}

/// A package-level gate that avoids parsing modifier blocks for ordinary records.
pub fn package_has_reflect(segments: &[Segment<'_>]) -> io::Result<bool> {
    for fss in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(fss, 65536, 65536)?;
        if tree.nodes.iter().any(|node| {
            matches!(
                node.node_type(),
                physique::NODE_REFLECT | physique::NODE_REFRACT
            )
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn inverse_affine(matrix: &MatrixRows) -> io::Result<MatrixRows> {
    let a = matrix;
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if !det.is_finite() || det.abs() < 1.0e-12 {
        return Err(invalid("reflect object matrix is singular"));
    }
    let inv = 1.0 / det;
    let mut out = [[0.0; 4]; 4];
    out[0][0] = (a[1][1] * a[2][2] - a[1][2] * a[2][1]) * inv;
    out[0][1] = (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * inv;
    out[0][2] = (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * inv;
    out[1][0] = (a[1][2] * a[2][0] - a[1][0] * a[2][2]) * inv;
    out[1][1] = (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * inv;
    out[1][2] = (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * inv;
    out[2][0] = (a[1][0] * a[2][1] - a[1][1] * a[2][0]) * inv;
    out[2][1] = (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * inv;
    out[2][2] = (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * inv;
    for row in 0..3 {
        out[row][3] = -(out[row][0] * a[0][3] + out[row][1] * a[1][3] + out[row][2] * a[2][3]);
    }
    out[3][3] = 1.0;
    Ok(out)
}

fn transform(matrix: &MatrixRows, value: [f32; 3], position: bool) -> [f32; 3] {
    std::array::from_fn(|row| {
        matrix[row][0] * value[0]
            + matrix[row][1] * value[1]
            + matrix[row][2] * value[2]
            + if position { matrix[row][3] } else { 0.0 }
    })
}

/// ENG VU0 slot 0x5a, 3275F8..327918. This deliberately does not pivot:
/// each diagonal is clamped to +/-1e-5 (upload at 328168), then eliminated.
/// A cofactor inverse has different results near zero native pivots.
fn native_inverse(matrix: &MatrixRows) -> io::Result<MatrixRows> {
    let mut out = *matrix;
    if !out.iter().flatten().all(|v| v.is_finite()) {
        return Err(invalid("nonfinite Reflect object matrix"));
    }
    // The renderer supplies affine object matrices. Native's negative fourth
    // pivot arm reads vf29.x rather than vf30.x; it is unreachable here.
    if out[3] != [0., 0., 0., 1.] {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Reflect requires an affine object matrix",
        ));
    }
    for pivot in 0..4 {
        let diagonal = out[pivot][pivot];
        let divisor = if diagonal < 0.0 {
            diagonal.min(-1.0e-5)
        } else {
            diagonal.max(1.0e-5)
        };
        let q = 1.0 / divisor;
        let factors = std::array::from_fn::<_, 4, _>(|row| -out[row][pivot]);
        for lane in &mut out[pivot] {
            *lane *= q;
        }
        out[pivot][pivot] = q;
        for row in 0..4 {
            if row == pivot {
                continue;
            }
            for column in 0..4 {
                if column != pivot {
                    out[row][column] += out[pivot][column] * factors[row];
                }
            }
            out[row][pivot] = factors[row] * q;
        }
    }
    Ok(out)
}

/// `m_mPoleMatrix` (constructors 2187B0/218EA0): identity with row 1 =
/// (0, 0, -1) and row 2 = (0, 1, 0).
const POLE: [[f32; 3]; 3] = [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]];

/// PrepareModifier 218D18: `basis.MulMatrix(m_mPoleMatrix)` (VU0 0x4a),
/// before the transpose that Apply's column walk undoes.
fn pole_basis(basis: &MatrixRows) -> MatrixRows {
    let mut out = *basis;
    for row in 0..3 {
        for column in 0..3 {
            out[row][column] = (basis[row][0] * POLE[0][column] + basis[row][1] * POLE[1][column])
                + basis[row][2] * POLE[2][column];
        }
    }
    out
}

fn normalized_basis(world: &MatrixRows) -> io::Result<MatrixRows> {
    let mut basis = *world;
    for column in 0..3 {
        let length = ((world[0][column] * world[0][column] + world[1][column] * world[1][column])
            + world[2][column] * world[2][column])
            .sqrt();
        if !length.is_finite() || length == 0.0 {
            return Err(invalid("Reflect object basis has a zero/nonfinite column"));
        }
        for row in 0..3 {
            basis[row][column] *= 1.0 / length;
        }
    }
    for row in 0..3 {
        basis[row][3] = 0.0;
    }
    Ok(basis)
}

pub fn reflected_uv(position: [f32; 3], normal: [f32; 3], eye: [f32; 3]) -> io::Result<[f32; 2]> {
    reflected_uv_with_basis(
        position,
        normal,
        eye,
        &[
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ],
    )
}

fn reflected_uv_with_basis(
    position: [f32; 3],
    normal: [f32; 3],
    eye: [f32; 3],
    basis: &MatrixRows,
) -> io::Result<[f32; 2]> {
    camera_uv(CameraUvKind::Reflect, position, normal, eye, basis)
}

fn camera_uv(
    kind: CameraUvKind,
    position: [f32; 3],
    normal: [f32; 3],
    eye: [f32; 3],
    basis: &MatrixRows,
) -> io::Result<[f32; 2]> {
    let d = std::array::from_fn::<_, 3, _>(|i| eye[i] - position[i]);
    let length = d.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
    if !length.is_finite() || length <= 0.0 {
        return Err(invalid("reflect eye coincides with a vertex"));
    }
    let dot = d.iter().zip(normal).map(|(a, b)| a * b).sum::<f32>();
    let (x, y, z) = match kind {
        CameraUvKind::Reflect => {
            // ENG3285A8..3285B0: (-D) + N * (2 dot(N,D)).
            let r = std::array::from_fn::<_, 3, _>(|i| (2.0 * dot * normal[i] - d[i]) / length);
            let [x, y, z] = transform(basis, r, false);
            (x, y, z)
        }
        CameraUvKind::Refract { coefficient } => {
            // VU0 program 1 5B0..650: R = (D + N * k dot(N,D)) / |D|, turned by
            // the basis and then scaled by R's own reciprocal length.
            let scale = coefficient * dot;
            let r = std::array::from_fn::<_, 3, _>(|i| (d[i] + normal[i] * scale) / length);
            let turned = transform(basis, r, false);
            let norm = r.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
            if !norm.is_finite() || norm <= 0.0 {
                return Err(invalid("refract view vector vanished"));
            }
            (turned[0] / norm, turned[1] / norm, turned[2] / norm)
        }
    };
    // 670..6B0: Refract negates Reflect's vertical term.
    let vertical = (18.0 / 49.0) * (y + y * y * y / 6.0);
    let v = match kind {
        CameraUvKind::Reflect => 0.5 + vertical,
        CameraUvKind::Refract { .. } => 0.5 - vertical,
    };
    let (t, base, sign) = if z.abs() >= x.abs() {
        (
            if z == 0.0 { 0.0 } else { x / z },
            if z >= 0.0 {
                0.5
            } else if x >= 0.0 {
                1.0
            } else {
                0.0
            },
            1.0,
        )
    } else {
        (z / x, if x < 0.0 { 0.25 } else { 0.75 }, -1.0)
    };
    let t2 = t * t;
    let series = t * (1.0 - t2 / 3.0 + t2 * t2 / 5.0 - t2 * t2 * t2 / 7.0);
    let u = base + sign * 0.172_697_37 * series;
    if !u.is_finite() || !v.is_finite() {
        return Err(invalid("reflect generated a nonfinite UV"));
    }
    Ok([u, v])
}

fn packed(value: f32) -> f32 {
    (value * 4096.0) as i32 as i16 as f32 / 4096.0
}

fn seam_u(raw_u: f32, group: u8, last_group: &mut u8, last_u: &mut f32, carry: &mut f32) -> f32 {
    if *last_group == group {
        let delta = raw_u - *last_u;
        if delta.abs() > 0.4 {
            *carry += if delta > 0.0 { -1.0 } else { 1.0 };
        }
    } else {
        *carry = 0.0;
    }
    *last_group = group;
    *last_u = raw_u;
    raw_u + *carry
}

/// Apply the native index/group order, including the ±1 seam carry and reset.
/// `positions` and `normals` are the already posed world streams uploaded by
/// the scene pass; the same instance world recovers their local-frame inputs.
pub fn apply_record(
    block: &CameraUvBlock,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &mut [[f32; 2]],
    world: &MatrixRows,
    camera_eye: [f32; 3],
) -> io::Result<usize> {
    let pairs = block.pairs.as_slice();
    if pairs.is_empty() {
        return Ok(0);
    }
    if positions.len() != normals.len() || positions.len() != uvs.len() {
        return Err(invalid(
            "reflect requires matching position, normal and UV streams",
        ));
    }
    let inverse = inverse_affine(world)?;
    let eye = transform(&native_inverse(world)?, camera_eye, true);
    let basis = normalized_basis(world)?;
    let basis = if block.pole {
        pole_basis(&basis)
    } else {
        basis
    };
    let mut last_group = 0u8;
    let mut last_u = 0.0;
    let mut carry = 0.0;
    for &[index, group] in pairs {
        let index = usize::from(index);
        let position = transform(
            &inverse,
            *positions
                .get(index)
                .ok_or_else(|| invalid("reflect position index outside record"))?,
            true,
        );
        let normal = transform(
            &inverse,
            *normals
                .get(index)
                .ok_or_else(|| invalid("reflect normal index outside record"))?,
            false,
        );
        let uv = camera_uv(block.kind, position, normal, eye, &basis)?;
        let u = seam_u(uv[0], group, &mut last_group, &mut last_u, &mut carry);
        let slot = uvs
            .get_mut(index)
            .ok_or_else(|| invalid("reflect UV index outside record"))?;
        *slot = [packed(u), packed(uv[1])];
    }
    Ok(pairs.len())
}

#[cfg(test)]
#[path = "../tests/unit/reflect/tests.rs"]
mod tests;
