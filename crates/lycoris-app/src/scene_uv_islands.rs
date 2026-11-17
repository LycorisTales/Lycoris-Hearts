//! UV islands of one mesh, for filtered sampling.
//!
//! A bilinear tap past a texel's centre reads the next texel; past an island's
//! edge that texel belongs to whatever the texture packs beside it, which at
//! host resolutions shows as a seam in the neighbour's colour.
//!
//! An island is the set of vertices joined by a shared index within a record
//! and by an identical position, UV and material across records. Each vertex
//! carries its island's UV box, the lowest and highest u and v the island
//! draws with; the scene shader keeps a filtered tap between the island's
//! first and last texel centres. A triangle lies in one island, so its corners
//! carry the same box and the shader reads it flat: an island edge on a texel
//! boundary stays exactly on it at every pixel. On an axis where the box lies
//! inside one texel cell, as a cap drawn at a single v does, the island has no
//! texels of its own and the shader leaves that axis unclamped.
//!
//! Membership is worked out once for a set of meshes. The boxes are measured
//! again on every write, because a UV modifier moves the UVs in place.
use lycoris_formats::model::Mesh;
use std::collections::HashMap;

/// Each instance's islands, by instance index.
pub(super) type Retained = Vec<Option<Islands>>;

/// A corner shared across records: its position and UV bits and material.
type Corner = ([u32; 3], [u32; 2], Option<usize>);

/// A box no finite UV has widened.
const EMPTY_BOX: [f32; 4] = [
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
];

/// What an [`Islands`] was worked out from, so its membership is reused only
/// for the same meshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    meshes: usize,
    vertices: usize,
    first_uvs: usize,
}

impl Key {
    pub(super) fn of(meshes: &[Mesh]) -> Self {
        Self {
            meshes: meshes.len(),
            vertices: meshes
                .iter()
                .map(|mesh| mesh.geometry.positions.len())
                .sum(),
            first_uvs: meshes
                .iter()
                .find_map(|mesh| mesh.geometry.uvs.as_ref())
                .map_or(0, |uvs| uvs.as_ptr() as usize),
        }
    }
}

/// One instance's UV islands.
#[derive(Debug)]
pub(super) struct Islands {
    key: Key,
    /// Where each record's vertices start in `members`, then where the last
    /// record's end.
    starts: Vec<usize>,
    /// Each vertex's island, numbered from zero.
    members: Vec<usize>,
    /// Each island's `[lowest u, highest u, lowest v, highest v]`.
    boxes: Vec<[f32; 4]>,
    /// The boxes measure the UVs of the write in progress.
    measured: bool,
}

fn root(parents: &mut [usize], mut at: usize) -> usize {
    while parents[at] != at {
        parents[at] = parents[parents[at]];
        at = parents[at];
    }
    at
}

fn join(parents: &mut [usize], a: usize, b: usize) {
    let (a, b) = (root(parents, a), root(parents, b));
    if a != b {
        parents[a.max(b)] = a.min(b);
    }
}

impl Islands {
    /// The islands of `meshes`, measured over their current UVs.
    pub(super) fn of(meshes: &[Mesh]) -> Self {
        let mut starts = Vec::with_capacity(meshes.len() + 1);
        let mut total = 0usize;
        for mesh in meshes {
            starts.push(total);
            total += mesh.geometry.positions.len();
        }
        starts.push(total);
        let mut parents: Vec<usize> = (0..total).collect();
        let mut shared: HashMap<Corner, usize> = HashMap::new();
        for (record, mesh) in meshes.iter().enumerate() {
            let start = starts[record];
            let count = mesh.geometry.positions.len();
            for triangle in &mesh.geometry.triangles {
                let [a, b, c] = triangle.map(|index| index as usize);
                if a < count && b < count && c < count {
                    join(&mut parents, start + a, start + b);
                    join(&mut parents, start + a, start + c);
                }
            }
            let Some(uvs) = mesh.geometry.uvs.as_ref() else {
                continue;
            };
            for (vertex, (point, uv)) in mesh.geometry.positions.iter().zip(uvs).enumerate() {
                let key = (point.map(f32::to_bits), uv.map(f32::to_bits), mesh.material);
                match shared.get(&key) {
                    Some(&other) => join(&mut parents, start + vertex, other),
                    None => {
                        shared.insert(key, start + vertex);
                    }
                }
            }
        }
        // An island's root is its first vertex, so the island is numbered
        // before any later vertex of it asks for its number.
        let mut members = Vec::with_capacity(total);
        let mut count = 0;
        for vertex in 0..total {
            let island = root(&mut parents, vertex);
            let number = if island == vertex {
                count += 1;
                count - 1
            } else {
                members[island]
            };
            members.push(number);
        }
        let mut islands = Self {
            key: Key::of(meshes),
            starts,
            members,
            boxes: vec![EMPTY_BOX; count],
            measured: false,
        };
        islands.measure(meshes);
        islands
    }

    /// Each island's box over the finite UVs `meshes` draw with now.
    fn measure(&mut self, meshes: &[Mesh]) {
        self.boxes.fill(EMPTY_BOX);
        for (record, mesh) in meshes.iter().enumerate() {
            let Some(uvs) = mesh.geometry.uvs.as_ref() else {
                continue;
            };
            let (Some(&start), Some(&end)) = (self.starts.get(record), self.starts.get(record + 1))
            else {
                continue;
            };
            let Some(members) = self.members.get(start..end) else {
                continue;
            };
            for (uv, &island) in uvs.iter().zip(members) {
                if !(uv[0].is_finite() && uv[1].is_finite()) {
                    continue;
                }
                if let Some(bounds) = self.boxes.get_mut(island) {
                    bounds[0] = bounds[0].min(uv[0]);
                    bounds[1] = bounds[1].max(uv[0]);
                    bounds[2] = bounds[2].min(uv[1]);
                    bounds[3] = bounds[3].max(uv[1]);
                }
            }
        }
        self.measured = true;
    }

    /// The box of vertex `vertex` of record `record`'s island, `[lowest u,
    /// highest u, lowest v, highest v]`, or `None` when the island has no
    /// finite UV.
    pub(super) fn bounds(&self, record: usize, vertex: usize) -> Option<[f32; 4]> {
        let start = *self.starts.get(record)?;
        let end = *self.starts.get(record + 1)?;
        let island = *self.members.get(start..end)?.get(vertex)?;
        self.boxes
            .get(island)
            .copied()
            .filter(|bounds| bounds[0] <= bounds[1])
    }
}

/// Starts a write: each retained instance's boxes are measured again, from
/// the UVs this write draws with, the first time the write asks for them.
pub(super) fn begin_write(retained: &mut Retained) {
    for islands in retained.iter_mut().flatten() {
        islands.measured = false;
    }
}

/// Instance `instance`'s islands for the write in progress: worked out again
/// when its meshes changed, and measured over their current UVs.
pub(super) fn current<'a>(
    retained: &'a mut Retained,
    instance: usize,
    meshes: &[Mesh],
) -> &'a Islands {
    if retained.len() <= instance {
        retained.resize_with(instance + 1, || None);
    }
    let key = Key::of(meshes);
    let entry = &mut retained[instance];
    if entry.as_ref().is_some_and(|islands| islands.key != key) {
        *entry = None;
    }
    let islands = entry.get_or_insert_with(|| Islands::of(meshes));
    if !islands.measured {
        islands.measure(meshes);
    }
    islands
}

#[cfg(test)]
#[path = "../tests/unit/scene_uv_islands/tests.rs"]
mod tests;
