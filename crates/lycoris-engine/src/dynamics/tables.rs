use crate::animation_driver::TRACK_NAME_BYTES;
use lycoris_formats::{chain::Segment, ssf};
use std::io;

pub const MANAGER_NODE_TYPE: u8 = 0x17;

pub const CAPSULE_NODE_TYPE: u8 = 0x18;

pub const SPHERE_NODE_TYPE: u8 = 0x19;

pub const PLANE_NODE_TYPE: u8 = 0x1A;

pub const BOX_NODE_TYPE: u8 = 0x1E;

pub const LIMITED_PLANE_NODE_TYPE: u8 = 0x20;
/// Sentinel word that marks the extended (friction-bearing) box payload.
pub const MODERN_BOX_MAGIC: u32 = 0x4CF1_39D0;

pub mod joint_flags {

    pub const GRAVITY: u8 = 0x01;

    pub const DRAG: u8 = 0x02;

    pub const REST_BLEND: u8 = 0x04;

    pub const POINT_CONSTRAINT: u8 = 0x08;

    pub const LANDSCAPE: u8 = 0x10;

    pub const RESET_TO_REST: u8 = 0x20;

    pub const FORCE: u8 = 0x40;
}

pub mod link_flags {
    /// Bit 0: this link takes part in collider tests.
    pub const COLLISION: u8 = 0x01;

    pub const TRIMMED: u8 = 0x02;

    pub const OFFSET: u8 = 0x04;

    pub const LOCAL_SPACE: u8 = 0x08;
    /// Every bit whose branch this port does not reproduce. Trim, offset and
    /// the local-space test are all ported.
    pub const UNPORTED: u8 = 0;
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JointSpec {
    pub node: u32,

    pub constraint: Option<u32>,

    pub mass: f32,

    pub radius: f32,

    pub motion_rate: f32,

    pub drag: f32,

    pub rest_rate: f32,

    pub fixed: bool,

    pub flags: u8,

    pub link_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LinkSpec {
    /// Index into the manager's joint table.
    pub source: u32,
    /// Index into the manager's joint table.
    pub target: u32,
    /// Link stiffness, used only by spring links.
    pub stiffness: f32,
    /// Link radius, added to the collider radius.
    pub radius: f32,
    /// Authored trim, start end.
    pub trim_start: f32,
    /// Authored trim, finish end.
    pub trim_end: f32,

    pub kind: u8,
    /// Link flags; see [`link_flags`].
    pub flags: u8,
    /// The link's own quad, used by the offset branch.
    pub offset: [f32; 3],
    /// The link's scale quad, used by the ellipsoid branch.
    pub scale: [f32; 3],
}

/// The collider payload, keeping an unrecognised subtype's identity rather
/// than inventing a sphere or a box for it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ColliderKind {
    Capsule {
        radius: f32,
        length: f32,
    },

    Sphere {
        radius: f32,
    },

    Box {
        extents: [f32; 3],
    },

    Plane,

    LimitedPlane {
        limit_x: f32,
        limit_z: f32,
    },
    /// An FSS node type whose construction has not been settled.
    Unsupported {
        node_type: u8,
    },
}

/// One collider or point-constraint node.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColliderSpec {
    /// FSS node index carrying the collider.
    pub node: u32,
    pub kind: ColliderKind,
    /// The collider's friction.
    pub friction: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ManagerSpec {
    /// The FSS node the manager itself hangs from.
    pub node: u32,
    /// The authored strong-motion blend.
    pub blend: f32,
    /// The constant force added when [`joint_flags::FORCE`].
    pub force: [f32; 3],
    pub joints: Vec<JointSpec>,
    pub links: Vec<LinkSpec>,
    /// The link-collision list.
    pub collisions: Vec<ColliderSpec>,
    /// The distinct point-constraint nodes the joints name.
    pub constraints: Vec<ColliderSpec>,
    /// Run the IK after collision instead of before.
    pub ik_after_collision: bool,
    /// The manager's owning object, which the header names when its owner
    /// byte is set: while that object's flags `& 0x59` are set, the manager's
    /// Run snaps its joints and returns.
    pub root: Option<u32>,
}

/// A collider or point-constraint node no manager of its tree claims. Tree
/// creation adds every such node to the engine-wide world lists.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldNode {
    pub spec: ColliderSpec,
    /// The node's name as the tree stores it, NUL padded.
    pub name: [u8; TRACK_NAME_BYTES],
}

/// One tree's world-list nodes, each list in tree order.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorldNodes {
    /// Capsules and spheres.
    pub collisions: Vec<WorldNode>,
    /// Planes, boxes and limited planes.
    pub constraints: Vec<WorldNode>,
}

impl WorldNodes {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.collisions.is_empty() && self.constraints.is_empty()
    }

    /// Heap bytes, on top of `size_of::<WorldNodes>()`.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        (self.collisions.capacity() + self.constraints.capacity())
            * std::mem::size_of::<WorldNode>()
    }
}

/// Which world list a tree node joins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldList {
    Collision,
    Constraint,
}

/// The world list a node of this category and type joins, if any. Only
/// categories 0 and 2 are created as these objects.
#[must_use]
pub fn world_list_of(category: u8, node_type: u8) -> Option<WorldList> {
    if !matches!(category, 0 | 2) {
        return None;
    }
    match node_type {
        CAPSULE_NODE_TYPE | SPHERE_NODE_TYPE => Some(WorldList::Collision),
        PLANE_NODE_TYPE | BOX_NODE_TYPE | LIMITED_PLANE_NODE_TYPE => Some(WorldList::Constraint),
        _ => None,
    }
}

/// The tree's world-list nodes: every collider and point constraint that is
/// neither in a manager's collision list nor a joint's constraint.
pub fn world_nodes<'a>(
    tree: &ssf::Tree<'a>,
    segments: &[Segment<'a>],
    managers: &[ManagerSpec],
) -> io::Result<WorldNodes> {
    let mut out = WorldNodes::default();
    for (index, node) in tree.nodes.iter().enumerate() {
        let Some(list) = world_list_of(node.category(), node.node_type()) else {
            continue;
        };
        let index = index as u32;
        let claimed = managers.iter().any(|manager| {
            manager.collisions.iter().any(|entry| entry.node == index)
                || manager
                    .joints
                    .iter()
                    .any(|joint| joint.constraint == Some(index))
        });
        if claimed {
            continue;
        }
        let mut name = [0u8; TRACK_NAME_BYTES];
        if let Some(source) = node.name {
            for (slot, byte) in name.iter_mut().zip(source.iter().take(TRACK_NAME_BYTES)) {
                *slot = *byte;
            }
        }
        let entry = WorldNode {
            spec: collider(tree, segments, index)?,
            name,
        };
        let list = match list {
            WorldList::Collision => &mut out.collisions,
            WorldList::Constraint => &mut out.constraints,
        };
        list.try_reserve(1).map_err(io::Error::other)?;
        list.push(entry);
    }
    Ok(out)
}

/// Bounds applied before any table is retained.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub max_managers: usize,
    pub max_joints: usize,
    pub max_links: usize,
    pub max_colliders: usize,
}

impl Default for Limits {
    /// Generous against every readable character package and still bounded:
    /// the largest observed manager is Jack's twelve-joint mantle.
    fn default() -> Self {
        Self {
            max_managers: 64,
            max_joints: 256,
            max_links: 1024,
            max_colliders: 256,
        }
    }
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn u32_at(data: &[u8], offset: usize) -> io::Result<u32> {
    data.get(offset..offset + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("NDNC word outside payload"))
}

fn i16_at(data: &[u8], offset: usize) -> io::Result<i16> {
    data.get(offset..offset + 2)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map(i16::from_le_bytes)
        .ok_or_else(|| invalid("NDNC halfword outside payload"))
}

fn u8_at(data: &[u8], offset: usize) -> io::Result<u8> {
    data.get(offset)
        .copied()
        .ok_or_else(|| invalid("NDNC byte outside payload"))
}

fn f32_at(data: &[u8], offset: usize) -> io::Result<f32> {
    Ok(f32::from_bits(u32_at(data, offset)?))
}

fn vec3_at(data: &[u8], offset: usize) -> io::Result<[f32; 3]> {
    Ok([
        f32_at(data, offset)?,
        f32_at(data, offset + 4)?,
        f32_at(data, offset + 8)?,
    ])
}

fn payload<'a>(node: &ssf::Node<'a>, segments: &[Segment<'a>]) -> io::Result<&'a [u8]> {
    let offset = node.segment_offset()? as usize;
    segments
        .iter()
        .find(|segment| segment.offset == offset)
        .map(Segment::payload)
        .ok_or_else(|| invalid("NDNC node names an absent chain segment"))
}

fn collider<'a>(
    tree: &ssf::Tree<'a>,
    segments: &[Segment<'a>],
    index: u32,
) -> io::Result<ColliderSpec> {
    let node = tree
        .nodes
        .get(index as usize)
        .ok_or_else(|| invalid(format!("NDNC collider node {index} outside the tree")))?;
    let data = payload(node, segments)?;
    let kind = match node.node_type() {
        CAPSULE_NODE_TYPE => ColliderKind::Capsule {
            radius: f32_at(data, 0)?,
            length: f32_at(data, 4)?,
        },
        SPHERE_NODE_TYPE => ColliderKind::Sphere {
            radius: f32_at(data, 0)?,
        },
        PLANE_NODE_TYPE => ColliderKind::Plane,
        LIMITED_PLANE_NODE_TYPE => {
            if u32_at(data, 0)? == MODERN_BOX_MAGIC {
                ColliderKind::LimitedPlane {
                    limit_x: f32_at(data, 8)?,
                    limit_z: f32_at(data, 12)?,
                }
            } else {
                ColliderKind::LimitedPlane {
                    limit_x: 0.0,
                    limit_z: 0.0,
                }
            }
        }
        BOX_NODE_TYPE => {
            let modern = u32_at(data, 0)? == MODERN_BOX_MAGIC;
            let base = if modern { 4 } else { 0 };
            // The authored order is x, z, y.
            let x = f32_at(data, base)?;
            let z = f32_at(data, base + 4)?;
            let y = f32_at(data, base + 8)?;
            ColliderKind::Box { extents: [x, y, z] }
        }
        // Keep the identity; the solver boundary diagnoses it. Never invent a
        // volume for a subtype whose construction has not been settled.
        other => ColliderKind::Unsupported { node_type: other },
    };
    let friction = match kind {
        ColliderKind::Capsule { .. } => f32_at(data, 8)?,
        ColliderKind::Sphere { .. } => f32_at(data, 4)?,
        ColliderKind::Box { .. } => {
            if u32_at(data, 0)? == MODERN_BOX_MAGIC {
                f32_at(data, 16)?
            } else {
                0.0
            }
        }

        ColliderKind::Plane | ColliderKind::LimitedPlane { .. } => {
            if u32_at(data, 0)? == MODERN_BOX_MAGIC {
                f32_at(data, 4)?
            } else {
                0.0
            }
        }
        ColliderKind::Unsupported { .. } => 0.0,
    };
    Ok(ColliderSpec {
        node: index,
        kind,
        friction,
    })
}

pub fn parse<'a>(
    tree: &ssf::Tree<'a>,
    segments: &[Segment<'a>],
    limits: Limits,
) -> io::Result<Vec<ManagerSpec>> {
    let nodes = tree.nodes.len();
    let node_ref = |index: u32| -> io::Result<u32> {
        if (index as usize) < nodes {
            Ok(index)
        } else {
            Err(invalid(format!(
                "NDNC node index {index} outside {nodes} nodes"
            )))
        }
    };
    let mut managers: Vec<ManagerSpec> = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        if node.node_type() != MANAGER_NODE_TYPE {
            continue;
        }
        if managers.len() >= limits.max_managers {
            return Err(invalid("NDNC manager budget exceeded"));
        }
        let data = payload(node, segments)?;
        let blend = f32_at(data, 0)?;
        let force = vec3_at(data, 4)?;
        let joint_count = i16_at(data, 16)?;
        let link_count = i16_at(data, 18)?;
        let collider_count = i16_at(data, 20)?;
        let ik_after_collision = u8_at(data, 22)? != 0;
        let has_root = u8_at(data, 23)? != 0;
        if joint_count < 0 || link_count < 0 || collider_count < 0 {
            return Err(invalid("NDNC negative counts"));
        }
        let (joint_count, link_count, collider_count) = (
            joint_count as usize,
            link_count as usize,
            collider_count as usize,
        );
        if joint_count > limits.max_joints
            || link_count > limits.max_links
            || collider_count > limits.max_colliders
        {
            return Err(invalid("NDNC table budget exceeded"));
        }
        let mut at = 24usize;
        let mut root = None;
        if has_root {
            let raw = u32_at(data, at)?;
            root = if raw == 0 { None } else { Some(node_ref(raw)?) };
            at += 4;
        }
        let mut joints = Vec::new();
        joints
            .try_reserve_exact(joint_count)
            .map_err(io::Error::other)?;
        for _ in 0..joint_count {
            let bone = node_ref(u32_at(data, at)?)?;
            let point = u32_at(data, at + 4)?;
            let mass = f32_at(data, at + 8)?;
            let radius = f32_at(data, at + 12)?;
            let motion_rate = f32_at(data, at + 16)?;
            let drag = f32_at(data, at + 20)?;
            let rest_rate = f32_at(data, at + 24)?;
            let fixed = u8_at(data, at + 28)? != 0;
            let mut flags = 0u8;
            for (bit, offset) in [
                (joint_flags::GRAVITY, at + 29),
                (joint_flags::DRAG, at + 30),
                (joint_flags::REST_BLEND, at + 31),
                (joint_flags::LANDSCAPE, at + 32),
                (joint_flags::RESET_TO_REST, at + 34),
                (joint_flags::FORCE, at + 35),
            ] {
                if u8_at(data, offset)? != 0 {
                    flags |= bit;
                }
            }
            if point != 0 {
                flags |= joint_flags::POINT_CONSTRAINT;
            }
            joints.push(JointSpec {
                node: bone,
                constraint: if point == 0 {
                    None
                } else {
                    Some(node_ref(point)?)
                },
                mass,
                radius,
                motion_rate,
                drag,
                rest_rate,
                fixed,
                flags,
                link_count: u32::from(u8_at(data, at + 33)?),
            });
            at += 36;
        }
        // The first link record's byte +26 selects the 52-byte extended form.
        let extended = link_count != 0 && u8_at(data, at + 26)? != 0;
        let mut links = Vec::new();
        links
            .try_reserve_exact(link_count)
            .map_err(io::Error::other)?;
        for _ in 0..link_count {
            let source = u32_at(data, at)?;
            let target = u32_at(data, at + 4)?;
            if source as usize >= joint_count || target as usize >= joint_count {
                return Err(invalid("NDNC joint link outside the joint table"));
            }
            let stiffness = f32_at(data, at + 8)?;
            let radius = f32_at(data, at + 12)?;
            let trim_start = f32_at(data, at + 16)?;
            let trim_end = f32_at(data, at + 20)?;

            let kind = u8::from(u8_at(data, at + 24)? != 0);
            let mut flags = 0u8;
            if u8_at(data, at + 25)? != 0 {
                flags |= link_flags::COLLISION;
            }
            if trim_start != 0.0 || trim_end != 0.0 {
                flags |= link_flags::TRIMMED;
            }
            let (mut offset, mut scale) = ([0.0; 3], [0.0; 3]);
            if extended {
                let bits = u8_at(data, at + 27)?;
                if bits & 1 != 0 {
                    flags |= link_flags::OFFSET;
                }
                if bits >> 1 != 0 {
                    flags |= link_flags::LOCAL_SPACE;
                }
                offset = vec3_at(data, at + 28)?;
                scale = vec3_at(data, at + 40)?;
            }
            links.push(LinkSpec {
                source,
                target,
                stiffness,
                radius,
                trim_start,
                trim_end,
                kind,
                flags,
                offset,
                scale,
            });
            at += if extended { 52 } else { 28 };
        }
        for (joint, spec) in joints.iter().enumerate() {
            let counted = links
                .iter()
                .filter(|link| link.source as usize == joint)
                .count();
            if spec.link_count as usize != counted {
                return Err(invalid(
                    "NDNC link counts disagree with their source joints",
                ));
            }
        }
        let mut collisions = Vec::new();
        collisions
            .try_reserve_exact(collider_count)
            .map_err(io::Error::other)?;
        for i in 0..collider_count {
            let reference = u32_at(data, at + 4 * i)?;
            collisions.push(collider(tree, segments, node_ref(reference)?)?);
        }
        let mut constraints: Vec<ColliderSpec> = Vec::new();
        for spec in &joints {
            let Some(point) = spec.constraint else {
                continue;
            };
            if constraints.iter().any(|entry| entry.node == point) {
                continue;
            }
            constraints.push(collider(tree, segments, point)?);
        }
        managers.push(ManagerSpec {
            node: index as u32,
            blend,
            force,
            joints,
            links,
            collisions,
            constraints,
            ik_after_collision,
            root,
        });
    }
    Ok(managers)
}

#[cfg(test)]
#[path = "../../tests/unit/dynamics/tables_tests.rs"]
mod tests;
