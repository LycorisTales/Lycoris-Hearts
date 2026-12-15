use crate::{blend::BlendMode, bucket};
use std::{collections::BTreeMap, io, sync::Arc};

/// A texture the record names, and whether the package's local texture list
/// resolves it. Presence is a property of the record's PRIM.TME, not of the
/// lookup: an unresolved reference is reported, never replaced by pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureBinding {
    /// Draw-record `+0x88`/`+0x8C` for slot A, `+0xE8`/`+0xEC` for slot B.
    pub reference: [u32; 2],
    /// Index into the FPS segment's local texture list, when
    /// `lycoris_formats::texture::by_id` resolves the stored ID unambiguously.
    pub local_entry: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundingSphere {
    pub center: [f32; 3],
    pub radius: f32,
}

impl BoundingSphere {
    /// The engine's fallback sphere for an object with no FPS body.
    pub const DEFAULT: Self = Self {
        center: [0.0, 0.0, 0.0],
        radius: 1.0e6,
    };
}

/// Which sphere a scene build gives its objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpherePolicy {
    /// The authored FPS sphere, with the engine's `(0, 0, 0, 1.0e6)` default
    /// when the object has no body. This is the engine's own sphere; see
    /// [`BoundingSphere`].
    #[default]
    AuthoredFpsSphere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DepthPolicy {
    #[default]
    NearPointDistance,
}

/// Where a submission's texture coordinates come from.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum UvSource {
    /// The record's stored UVs, as every first pass and a reuse-UV second pass
    /// draw them.
    #[default]
    Stored,
    /// The sphere-map reflection shader, reflecting the direction from each
    /// vertex to the eye. The coordinates are generated at draw time from the
    /// posed world position and normal and the camera eye.
    SphereVertexEye,
    /// The sphere-map reflection shader, reflecting one direction for the
    /// whole record: from the object's origin to the eye.
    SphereObjectEye,
    /// A second stored UV block, one pair per vertex in the record's order.
    Block(Arc<[[f32; 2]]>),
}

impl UvSource {
    /// Whether the sphere-map shader generates the coordinates.
    pub fn sphere_map(&self) -> bool {
        matches!(self, Self::SphereVertexEye | Self::SphereObjectEye)
    }
}

/// One record, resolved to a submission.
#[derive(Debug, Clone)]
pub struct DrawItem {
    /// `<node name>#<record index>`, with a `b` suffix for a second pass.
    /// `None` when the node's stored name is not decodable; the node and record
    /// indices identify it either way.
    pub name: Option<String>,
    /// The object array's creation order. Zero for a single-model scene.
    pub model_index: u32,
    /// The SSF node index inside its tree.
    pub node_index: u32,
    /// The record's index inside its mesh, in file order.
    pub record_index: u32,
    /// Source-authored direct picture: zero is the ordinary scene.
    pub render_pass: u8,
    /// Runtime clone requests, where bit `(pass - 1)` names that pass.
    pub clone_passes: u32,
    pub bucket: u8,
    pub blend: BlendMode,
    pub texture: Option<TextureBinding>,
    pub triangles: u32,
    /// No flagged record precedes this one in its mesh, so the state it draws
    /// with came from whatever object was painted before. A reported unknown.
    pub inherits_state: bool,
    pub textured: bool,
    pub two_sided: bool,
    /// `None` only when the record inherits: the archive cannot say.
    pub zmsk: Option<bool>,
    /// FPS `+0x4E` enables light preparation and the active draw's q8.y
    /// selects a shaded VU kernel rather than colour-rate-only processing.
    pub lit: bool,
    /// FPS `+0x4F`: a triangle leaving the clip volume near the camera is
    /// clipped rather than dropped.
    pub scissoring: bool,
    pub second_pass: bool,
    /// Where the submission's texture coordinates come from. Only a second
    /// pass takes them from anywhere but the stored UVs.
    pub uv_source: UvSource,

    pub shadow: bool,
    pub screen_locked: bool,
    /// Sum of the record's four vertex colour columns on the 128 = 1.0 scale.
    pub colour_sum: f64,
    /// The owning object's world sphere, shared by every record of the node.
    pub sphere: Option<BoundingSphere>,

    pub forced_sort_depth: Option<f32>,
    /// Effective material or object transparency places this record at the
    /// back of a partitioned polygon. Its additional passes travel with it.
    pub transparent_tail: bool,
}

/// The build-order item list for one scene, before any paint ordering.
#[derive(Debug, Default)]
pub struct PaintList {
    pub items: Vec<DrawItem>,
}

/// Inspection keeps the eye-distance policy. Live submissions use the selected view.
#[derive(Clone, Copy)]
pub enum SortCamera {
    Eye([f32; 3]),
    ViewZ([f32; 4]),
}

impl SortCamera {
    fn depth(self, item: &DrawItem, policy: DepthPolicy) -> f64 {
        if let Some(depth) = item.forced_sort_depth {
            return f64::from(depth);
        }
        match self {
            Self::Eye(eye) => object_depth(item, eye, policy),
            Self::ViewZ(row) => {
                use lycoris_core::r5900::vector::{add, mul, sub};
                let sphere = item.sphere.unwrap_or(BoundingSphere::DEFAULT);
                let [x, y, z] = sphere.center;
                let xy = add(mul(row[0], x), mul(row[1], y));
                let depth = add(add(xy, mul(row[2], z)), row[3]);
                f64::from(sub(depth, sphere.radius))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ObjectSpan {
    bucket: u8,
    depth: f64,
    start: usize,
    end: usize,
}

/// Equal keys stop both scans. Sorting equal entries by a secondary key
/// would lose the exchanges made by the midpoint partition.
fn sort_objects(objects: &mut [ObjectSpan]) {
    fn partition(mut group: &mut [ObjectSpan]) {
        while group.len() > 10 {
            let pivot = group[(group.len() - 1) / 2].depth;
            let (mut left, mut right) = (0, group.len() - 1);
            loop {
                while group[left].depth > pivot {
                    left += 1;
                }
                while group[right].depth < pivot {
                    right -= 1;
                }
                if left >= right {
                    break;
                }
                group.swap(left, right);
                left += 1;
                right -= 1;
            }
            // Recurse on the smaller side to bound the stack. A pivot
            // that met itself belongs to neither remaining partition.
            let (lo, rest) = group.split_at_mut(left);
            let hi = &mut rest[right + 1 - left..];
            if lo.len() < hi.len() {
                partition(lo);
                group = hi;
            } else {
                partition(hi);
                group = lo;
            }
        }
    }
    partition(objects);
    for i in 1..objects.len() {
        let item = objects[i];
        let mut j = i;
        while j > 0 && objects[j - 1].depth < item.depth {
            objects[j] = objects[j - 1];
            j -= 1;
        }
        objects[j] = item;
    }
}

impl PaintList {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn paint_order(&self, eye: [f32; 3], depth_policy: DepthPolicy) -> io::Result<Vec<usize>> {
        self.paint_order_with_registration(eye, depth_policy, &BTreeMap::new())
    }

    /// Live handler registration serials preserve the manager's append order even
    /// when a retired character slot is reused. Empty input keeps the
    /// inspection scene's explicitly supplied model-index ordering.
    pub fn paint_order_with_registration(
        &self,
        eye: [f32; 3],
        depth_policy: DepthPolicy,
        registrations: &BTreeMap<u32, u64>,
    ) -> io::Result<Vec<usize>> {
        self.paint_order_with_camera_eyes(eye, None, depth_policy, registrations)
    }

    /// Ordinary assigned-camera nodes use that camera's eye for their cached
    /// sort key, chosen before sphere culling writes it. The depth sort then
    /// orders that cached scalar, regardless of its bucket.
    /// A portrait/multipass camera override supplies its own single eye.
    pub fn paint_order_with_camera_eyes(
        &self,
        eye: [f32; 3],
        specified_eye: Option<[f32; 3]>,
        depth_policy: DepthPolicy,
        registrations: &BTreeMap<u32, u64>,
    ) -> io::Result<Vec<usize>> {
        self.paint_order_admitted(
            SortCamera::Eye(eye),
            specified_eye.map(SortCamera::Eye),
            depth_policy,
            registrations,
            |_, _| true,
        )
    }

    pub fn paint_order_admitted(
        &self,
        camera: SortCamera,
        specified: Option<SortCamera>,
        depth_policy: DepthPolicy,
        registrations: &BTreeMap<u32, u64>,
        mut admit: impl FnMut(usize, &DrawItem) -> bool,
    ) -> io::Result<Vec<usize>> {
        let mut records = Vec::new();
        records
            .try_reserve_exact(self.items.len())
            .map_err(io::Error::other)?;
        for (i, item) in self.items.iter().enumerate() {
            if admit(i, item) {
                records.push(i);
            }
        }
        // Recreate registration order before the per-bucket partition.
        records.sort_by_cached_key(|&i| {
            let item = &self.items[i];
            (
                item.bucket,
                registrations
                    .get(&item.model_index)
                    .copied()
                    .unwrap_or(u64::from(item.model_index)),
                item.model_index,
                item.node_index,
            )
        });
        let mut objects = Vec::new();
        let mut start = 0;
        while start < records.len() {
            let first = &self.items[records[start]];
            let mut end = start + 1;
            let mut source = first;
            while end < records.len() {
                let item = &self.items[records[end]];
                if (item.bucket, item.model_index, item.node_index)
                    != (first.bucket, first.model_index, first.node_index)
                {
                    break;
                }
                if item.forced_sort_depth.is_some() {
                    source = item;
                }
                end += 1;
            }
            let selected = if source.screen_locked {
                specified.unwrap_or(camera)
            } else {
                camera
            };
            let depth = if bucket::is_sorted(first.bucket) {
                selected.depth(source, depth_policy)
            } else {
                0.
            };
            objects.push(ObjectSpan {
                bucket: first.bucket,
                depth,
                start,
                end,
            });
            start = end;
        }
        for group in objects.chunk_by_mut(|a, b| a.bucket == b.bucket) {
            if bucket::is_sorted(group[0].bucket) {
                sort_objects(group);
            }
        }
        let mut order = Vec::new();
        order
            .try_reserve_exact(records.len())
            .map_err(io::Error::other)?;
        for object in objects {
            let indices = &records[object.start..object.end];
            if indices.len() == 1 || !indices.iter().any(|&i| self.items[i].transparent_tail) {
                order.extend_from_slice(indices);
                continue;
            }
            // Material inheritance was resolved in file order. The polygon
            // writer fills from opposite ends, preserving pass order per record.
            let groups =
                indices.chunk_by(|&a, &b| self.items[a].record_index == self.items[b].record_index);
            let mut tail = order.len() + indices.len();
            let mut head = order.len();
            order.resize(tail, 0);
            for group in groups {
                let start = if self.items[group[0]].transparent_tail {
                    tail -= group.len();
                    tail
                } else {
                    let pos = head;
                    head += group.len();
                    pos
                };
                order[start..start + group.len()].copy_from_slice(group);
            }
        }
        Ok(order)
    }

    pub fn shadow_resolve_index(&self, order: &[usize], receivers: &[u32]) -> Option<usize> {
        if receivers.is_empty() {
            return None;
        }
        for (position, &index) in order.iter().enumerate() {
            let item = self.items.get(index)?;
            if item.bucket != bucket::UNSORTED_DEFAULT {
                return Some(position);
            }
            if !receivers.contains(&item.model_index) {
                return Some(position);
            }
        }
        Some(order.len())
    }
}

fn object_depth(item: &DrawItem, eye: [f32; 3], policy: DepthPolicy) -> f64 {
    if let Some(forced) = item.forced_sort_depth {
        return f64::from(forced);
    }
    let sphere = item.sphere.unwrap_or(BoundingSphere::DEFAULT);
    match policy {
        DepthPolicy::NearPointDistance => {
            let mut squared = 0.0f64;
            for (center, eye) in sphere.center.iter().zip(eye.iter()) {
                let delta = f64::from(*center) - f64::from(*eye);
                squared += delta * delta;
            }
            squared.sqrt() - f64::from(sphere.radius)
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/paint/tests.rs"]
mod tests;
