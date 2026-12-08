use crate::{blend::BlendMode, bucket};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    io,
    sync::Arc,
};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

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
}

/// The build-order item list for one scene, before any paint ordering.
#[derive(Debug, Default)]
pub struct PaintList {
    pub items: Vec<DrawItem>,
}

/// One object's key in the paint order.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ObjectKey {
    bucket: u8,

    depth_key: f64,
    model_index: u32,
    registration: u64,
    node_index: u32,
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
        let mut depths: BTreeMap<(u8, u32, u32), f64> = BTreeMap::new();
        for item in &self.items {
            let group = (item.bucket, item.model_index, item.node_index);
            let item_eye = match (item.screen_locked, specified_eye) {
                (true, Some(specified)) => specified,
                _ => eye,
            };
            let key = if bucket::is_sorted(item.bucket) {
                -object_depth(item, item_eye, depth_policy)
            } else {
                0.0
            };
            match depths.entry(group) {
                Entry::Vacant(slot) => {
                    slot.insert(key);
                }
                Entry::Occupied(mut slot) => {
                    // Every record of a node shares one sphere, so the first
                    // answer settles the group; an engine-written depth on any
                    // record of it takes over, matching the reference's
                    // "first non-zero forced depth wins" rule.
                    if item.forced_sort_depth.is_some() {
                        slot.insert(key);
                    }
                }
            }
        }
        let mut keys = Vec::new();
        keys.try_reserve_exact(self.items.len())
            .map_err(io::Error::other)?;
        for item in &self.items {
            let group = (item.bucket, item.model_index, item.node_index);
            let depth_key = *depths
                .get(&group)
                .ok_or_else(|| invalid("paint group depth missing"))?;
            keys.push(ObjectKey {
                bucket: item.bucket,
                depth_key,
                model_index: item.model_index,
                registration: registrations
                    .get(&item.model_index)
                    .copied()
                    .unwrap_or(u64::from(item.model_index)),
                node_index: item.node_index,
            });
        }
        let mut order = Vec::new();
        order
            .try_reserve_exact(self.items.len())
            .map_err(io::Error::other)?;
        order.extend(0..self.items.len());
        order.sort_by(|&left, &right| {
            let a = keys[left];
            let b = keys[right];
            a.bucket
                .cmp(&b.bucket)
                .then(a.depth_key.total_cmp(&b.depth_key))
                .then(a.registration.cmp(&b.registration))
                .then(a.model_index.cmp(&b.model_index))
                .then(a.node_index.cmp(&b.node_index))
                .then(left.cmp(&right))
        });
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
