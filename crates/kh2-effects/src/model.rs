//! DPD models: primitive groups drawn over one shared vertex list.
//!
//! A model blob is a 16-byte head (slot id, packet size) followed by the
//! model header; every offset in the header counts from the header.

use crate::Error;
use crate::dpd::Tex0;
use crate::read::*;

/// Primitive kind that ends a model's group list.
pub const KIND_END: i8 = -1;
/// Textured triangles whose group header carries an extra register pair.
pub const KIND_TRIANGLE_REG: i8 = 32;

/// Bytes per primitive record of a kind.
pub fn record_size(kind: i8) -> Option<usize> {
    Some(match kind {
        0 => 20,
        1 => 28,
        2 | KIND_TRIANGLE_REG => 32,
        3 => 40,
        4 => 24,
        5 => 32,
        6 => 40,
        7 => 48,
        _ => return None,
    })
}

/// Corners per primitive: kinds 4..7 are quads, the rest triangles.
pub fn corners(kind: i8) -> usize {
    if (4..=7).contains(&kind) { 4 } else { 3 }
}

/// Kinds with texture coordinates.
pub fn textured(kind: i8) -> bool {
    matches!(kind, 2 | 3 | 6 | 7 | KIND_TRIANGLE_REG)
}

/// Kinds with normal indices (lit by the model's normals).
pub fn lit(kind: i8) -> bool {
    matches!(kind, 1 | 3 | 5 | 7)
}

/// One triangle or quad. Only the first [`corners`] entries are used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Poly {
    /// Vertex colours, R G B A with 0x80 = 1.0.
    pub colours: [[u8; 4]; 4],
    /// Indices into [`Model::positions`].
    pub vertices: [u16; 4],
    /// Texture coordinates, 4096 = the full texture width or height.
    pub uvs: [[u16; 2]; 4],
    /// Indices into [`Model::normals`].
    pub normals: [u16; 4],
}

/// A run of primitives of one kind sharing a texture.
#[derive(Clone, Debug, PartialEq)]
pub struct PrimGroup {
    /// Header byte 0, kept as stored.
    pub byte0: u8,
    pub kind: i8,
    /// Header word at +4, kept as stored.
    pub word4: u32,
    /// TEX0 the group draws with (zero for untextured kinds).
    pub tex0: Tex0,
    /// Kind 32 only: the header words at +0x10, +0x14 and +0x18.
    pub extra: Option<(u32, u32, u64)>,
    pub polys: Vec<Poly>,
}

impl PrimGroup {
    pub fn corners(&self) -> usize {
        corners(self.kind)
    }

    pub fn textured(&self) -> bool {
        textured(self.kind)
    }

    pub fn lit(&self) -> bool {
        lit(self.kind)
    }
}

/// Model flag bit: depth writes stay off.
pub const MODEL_NO_DEPTH_WRITE: u32 = 1;
/// Model flag bit: back faces are drawn.
pub const MODEL_TWO_SIDED: u32 = 2;
/// Model flag bit: textures repeat instead of clamping.
pub const MODEL_REPEAT: u32 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// Slot the effect records name the model by.
    pub id: i16,
    /// Head bytes 2..8 and 12..16, kept as stored.
    pub head: [u8; 10],
    /// Packet bytes the draw reserves.
    pub packet_size: u32,
    /// [`MODEL_NO_DEPTH_WRITE`], [`MODEL_TWO_SIDED`], [`MODEL_REPEAT`].
    pub flags: u32,
    /// Header half-word at +0x10; the strip programs read it as their
    /// segment count.
    pub segments: i16,
    /// GS ALPHA register: low byte and FIX.
    pub alpha: u8,
    pub alpha_fix: u8,
    /// Header words at +0x18 and +0x1c, kept as stored.
    pub tail: [u32; 2],
    /// Vertex positions in model units.
    pub positions: Vec<[i16; 3]>,
    /// Unit normals in 1/4096 units.
    pub normals: Vec<[i16; 3]>,
    pub groups: Vec<PrimGroup>,
}

impl Model {
    /// Reads one model blob (as listed in the DPD).
    pub fn parse(v: &[u8]) -> Result<Self, Error> {
        let w = "DPD model";
        let d = v
            .get(16..)
            .ok_or_else(|| Error::new("DPD model: blob shorter than its head"))?;
        let mut head = [0u8; 10];
        head[..6].copy_from_slice(slice(v, 2, 6, w)?);
        head[6..].copy_from_slice(slice(v, 12, 4, w)?);
        let prim_off = i32_at(d, 4, w)?;
        let pos_off = i32_at(d, 8, w)?;
        let nrm_off = i32_at(d, 12, w)?;
        let nvtx = u16_at(d, 0x12, w)? as usize;
        let nnrm = i16_at(d, 0x14, w)?.max(0) as usize;
        let off = |o: i32, what: &str| -> Result<usize, Error> {
            usize::try_from(o).map_err(|_| Error::new(format!("DPD model: {what} offset {o}")))
        };
        let read3 = |at: usize, n: usize, what: &str| -> Result<Vec<[i16; 3]>, Error> {
            slice(d, at, n * 6, what)?;
            Ok((0..n)
                .map(|i| {
                    let p = at + 6 * i;
                    [0, 2, 4].map(|k| i16::from_le_bytes([d[p + k], d[p + k + 1]]))
                })
                .collect())
        };
        let positions = read3(off(pos_off, "position")?, nvtx, "DPD model positions")?;
        let normals = read3(off(nrm_off, "normal")?, nnrm, "DPD model normals")?;

        let mut groups = Vec::new();
        let mut p = off(prim_off, "primitive")?;
        loop {
            let kind = u8_at(d, p + 1, w)? as i8;
            if kind == KIND_END {
                break;
            }
            let size = record_size(kind)
                .ok_or_else(|| Error::new(format!("DPD model: primitive kind {kind} at {p:#x}")))?;
            let count = i16_at(d, p + 2, w)?.max(0) as usize;
            let mut g = PrimGroup {
                byte0: u8_at(d, p, w)?,
                kind,
                word4: u32_at(d, p + 4, w)?,
                tex0: Tex0::new(u64_at(d, p + 8, w)?),
                extra: None,
                polys: Vec::with_capacity(count),
            };
            let mut r = p + 16;
            if kind == KIND_TRIANGLE_REG {
                g.extra = Some((
                    u32_at(d, p + 0x10, w)?,
                    u32_at(d, p + 0x14, w)?,
                    u64_at(d, p + 0x18, w)?,
                ));
                r = p + 32;
            }
            slice(d, r, size * count, "DPD model primitives")?;
            let corners = corners(kind);
            let tex = textured(kind);
            let lit = lit(kind);
            for _ in 0..count {
                g.polys.push(read_poly(d, r, corners, tex, lit));
                r += size;
            }
            groups.push(g);
            if groups.len() > d.len() / 16 {
                return Err(Error::new("DPD model: primitive list never ends"));
            }
            p = r;
        }
        Ok(Self {
            id: i16_at(v, 0, w)?,
            head,
            packet_size: u32_at(v, 8, w)?,
            flags: u32_at(d, 0, w)?,
            segments: i16_at(d, 0x10, w)?,
            alpha: u8_at(d, 0x16, w)?,
            alpha_fix: u8_at(d, 0x17, w)?,
            tail: [u32_at(d, 0x18, w)?, u32_at(d, 0x1c, w)?],
            positions,
            normals,
            groups,
        })
    }
}

/// Record layout: colours, vertex indices (eight bytes; triangles pad), then
/// texture coordinates and normal indices when the kind has them.
fn read_poly(d: &[u8], r: usize, corners: usize, tex: bool, lit: bool) -> Poly {
    let h = |at: usize| u16::from_le_bytes([d[at], d[at + 1]]);
    let mut p = Poly::default();
    for c in 0..corners {
        p.colours[c].copy_from_slice(&d[r + 4 * c..r + 4 * c + 4]);
    }
    let idx = r + 4 * corners;
    for c in 0..corners {
        p.vertices[c] = h(idx + 2 * c);
    }
    let mut at = idx + 8;
    if tex {
        for c in 0..corners {
            p.uvs[c] = [h(at + 4 * c), h(at + 4 * c + 2)];
        }
        at += 4 * corners;
    }
    if lit {
        for c in 0..corners {
            p.normals[c] = h(at + 2 * c);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model blob with one group of `polys` records of `kind`.
    fn blob(kind: i8, recs: &[Vec<u8>], positions: &[[i16; 3]]) -> Vec<u8> {
        let size = record_size(kind).unwrap();
        let hdr = if kind == KIND_TRIANGLE_REG { 32 } else { 16 };
        let prim_off = 0x20usize;
        let end_at = prim_off + hdr + size * recs.len();
        let pos_off = end_at + 16;
        let nrm_off = pos_off + 6 * positions.len();
        let mut v = vec![0u8; 16 + nrm_off + 8];
        v[0..2].copy_from_slice(&7i16.to_le_bytes());
        v[8..12].copy_from_slice(&0x440u32.to_le_bytes());
        let d = 16;
        v[d..d + 4].copy_from_slice(&5u32.to_le_bytes());
        v[d + 4..d + 8].copy_from_slice(&(prim_off as i32).to_le_bytes());
        v[d + 8..d + 12].copy_from_slice(&(pos_off as i32).to_le_bytes());
        v[d + 12..d + 16].copy_from_slice(&(nrm_off as i32).to_le_bytes());
        v[d + 0x10..d + 0x12].copy_from_slice(&3i16.to_le_bytes());
        v[d + 0x12..d + 0x14].copy_from_slice(&(positions.len() as i16).to_le_bytes());
        v[d + 0x16] = 0x44;
        v[d + 0x17] = 0x80;
        let p = d + prim_off;
        v[p + 1] = kind as u8;
        v[p + 2..p + 4].copy_from_slice(&(recs.len() as i16).to_le_bytes());
        v[p + 8..p + 16].copy_from_slice(&0x4007_c005_9d30_b000u64.to_le_bytes());
        if kind == KIND_TRIANGLE_REG {
            v[p + 0x10..p + 0x14].copy_from_slice(&0x11u32.to_le_bytes());
            v[p + 0x18..p + 0x20].copy_from_slice(&0x22u64.to_le_bytes());
        }
        for (i, r) in recs.iter().enumerate() {
            let at = p + hdr + size * i;
            v[at..at + r.len()].copy_from_slice(r);
        }
        v[d + end_at + 1] = 0xff;
        for (i, q) in positions.iter().enumerate() {
            for (k, x) in q.iter().enumerate() {
                let at = d + pos_off + 6 * i + 2 * k;
                v[at..at + 2].copy_from_slice(&x.to_le_bytes());
            }
        }
        v
    }

    fn le16(v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    #[test]
    fn textured_quad_layout() {
        let mut r = vec![
            1, 2, 3, 0x80, 4, 5, 6, 0x40, 7, 8, 9, 0x20, 10, 11, 12, 0x10,
        ];
        r.extend(le16(&[0, 1, 2, 3]));
        r.extend(le16(&[16, 4080, 16, 16, 2000, 4080, 2000, 16]));
        let m = Model::parse(&blob(6, &[r], &[[1, -2, 3], [4, 5, -6], [0; 3], [9; 3]])).unwrap();
        assert_eq!((m.id, m.packet_size, m.flags, m.segments), (7, 0x440, 5, 3));
        assert_eq!((m.alpha, m.alpha_fix), (0x44, 0x80));
        assert_eq!(m.positions[1], [4, 5, -6]);
        assert_eq!(m.groups.len(), 1);
        let g = &m.groups[0];
        assert_eq!(
            (g.kind, g.corners(), g.textured(), g.lit()),
            (6, 4, true, false)
        );
        assert_eq!(g.tex0.tbp, 0x3000);
        let p = &g.polys[0];
        assert_eq!(p.colours[1], [4, 5, 6, 0x40]);
        assert_eq!(p.vertices, [0, 1, 2, 3]);
        assert_eq!(p.uvs, [[16, 4080], [16, 16], [2000, 4080], [2000, 16]]);
    }

    #[test]
    fn lit_triangle_layout() {
        // Kind 3: colours (12), indices (6 + 2 pad), uvs (12), normals (6 + 2 pad).
        let mut r = vec![0x80; 12];
        r.extend(le16(&[2, 1, 0, 0]));
        r.extend(le16(&[1, 2, 3, 4, 5, 6]));
        r.extend(le16(&[9, 8, 7, 0]));
        let m = Model::parse(&blob(3, &[r.clone(), r], &[[0; 3]; 3])).unwrap();
        let g = &m.groups[0];
        assert_eq!(
            (g.corners(), g.textured(), g.lit(), g.polys.len()),
            (3, true, true, 2)
        );
        let p = &g.polys[1];
        assert_eq!(&p.vertices[..3], &[2, 1, 0]);
        assert_eq!(&p.uvs[..3], &[[1, 2], [3, 4], [5, 6]]);
        assert_eq!(&p.normals[..3], &[9, 8, 7]);
    }

    #[test]
    fn register_triangles_have_a_long_header() {
        let mut r = vec![0x80; 12];
        r.extend(le16(&[0, 1, 2, 0, 1, 2, 3, 4, 5, 6]));
        let m = Model::parse(&blob(KIND_TRIANGLE_REG, &[r], &[[0; 3]; 3])).unwrap();
        let g = &m.groups[0];
        assert_eq!(g.extra, Some((0x11, 0, 0x22)));
        assert_eq!(&g.polys[0].uvs[..3], &[[1, 2], [3, 4], [5, 6]]);
    }

    #[test]
    fn unknown_kind_is_an_error() {
        let mut v = blob(4, &[vec![0; 24]], &[[0; 3]; 4]);
        v[16 + 0x20 + 1] = 9;
        assert!(Model::parse(&v).is_err());
    }
}
