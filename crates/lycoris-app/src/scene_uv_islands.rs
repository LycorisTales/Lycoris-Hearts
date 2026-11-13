//! UV islands of one mesh, for filtered sampling.
//!
//! A bilinear tap reads the texel past the one it lands in once the sample
//! point passes that texel's centre. Inside an island the next texel is the
//! same picture; past an island's edge it belongs to whatever the texture
//! packs beside it. The console renders at 512x448, where a pixel spans
//! several texels and almost never lands in that sliver; at host resolutions
//! a whole column does, and a mirrored face drew its neighbour's colour down
//! the centre line (Jiorus's chin, character 86: the face's centre UV is
//! 81.625 texels, and texel 82 is the moustache's grey).
//!
//! An island is the set of vertices joined by a shared index within a record
//! and by an identical position, UV and material across records. Each vertex
//! carries its UV's distances to the island's lowest and highest u and v; the
//! scene shader keeps a filtered tap between the island's first and last
//! texel centres. Every corner of a triangle is in one island, so the
//! distances walk across it as exactly as the UV does.
use lycoris_formats::model::Mesh;
use std::collections::HashMap;

/// One instance's retained answer per instance index: the meshes it was
/// computed from and each record's per-vertex distances.
pub(super) type Retained = Vec<Option<(Key, Vec<Vec<[f32; 4]>>)>>;

/// A corner shared across records: its position and UV bits and material.
type Corner = ([u32; 3], [u32; 2], Option<usize>);

/// What [`offsets`] was computed from, so a retained answer is reused only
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

/// Each record's per-vertex `[u - lowest u, highest u - u, v - lowest v,
/// highest v - v]` over its UV island, indexed like its positions.
pub(super) fn offsets(meshes: &[Mesh]) -> Vec<Vec<[f32; 4]>> {
    let mut starts = Vec::with_capacity(meshes.len());
    let mut total = 0usize;
    for mesh in meshes {
        starts.push(total);
        total += mesh.geometry.positions.len();
    }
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
    // Each island's UV box.
    let mut boxes: HashMap<usize, [f32; 4]> = HashMap::new();
    for (record, mesh) in meshes.iter().enumerate() {
        let Some(uvs) = mesh.geometry.uvs.as_ref() else {
            continue;
        };
        for (vertex, uv) in uvs.iter().enumerate().take(mesh.geometry.positions.len()) {
            if !(uv[0].is_finite() && uv[1].is_finite()) {
                continue;
            }
            let island = root(&mut parents, starts[record] + vertex);
            let bounds = boxes.entry(island).or_insert([uv[0], uv[1], uv[0], uv[1]]);
            bounds[0] = bounds[0].min(uv[0]);
            bounds[1] = bounds[1].min(uv[1]);
            bounds[2] = bounds[2].max(uv[0]);
            bounds[3] = bounds[3].max(uv[1]);
        }
    }
    meshes
        .iter()
        .enumerate()
        .map(|(record, mesh)| {
            let count = mesh.geometry.positions.len();
            let uvs = mesh.geometry.uvs.as_deref().unwrap_or(&[]);
            (0..count)
                .map(|vertex| {
                    let Some(uv) = uvs.get(vertex) else {
                        return [0.0; 4];
                    };
                    let island = root(&mut parents, starts[record] + vertex);
                    let Some(&[low_u, low_v, high_u, high_v]) = boxes.get(&island) else {
                        return [0.0; 4];
                    };
                    [uv[0] - low_u, high_u - uv[0], uv[1] - low_v, high_v - uv[1]]
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/scene_uv_islands/tests.rs"]
mod tests;
