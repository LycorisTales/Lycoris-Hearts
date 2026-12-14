//! The model facts the character clip-out list reads from a character's SSF
//! handler: which node objects go on the list, and the bounding sphere the
//! view-frustum test checks each by.
use std::io;

/// Object-facing inputs shared by map modifiers and depth sampling.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FacingGate {
    pub enabled: bool,
    pub parent: Option<u32>,
    pub parent_world: Option<crate::dynamics::Matrix>,
}
impl FacingGate {
    pub(crate) fn new(
        tree: &lycoris_formats::ssf::Tree<'_>,
        parents: &[Option<usize>],
        index: usize,
        inherit: bool,
    ) -> Self {
        let flags = tree.nodes[index].object_flags().unwrap_or_default();
        let enabled = flags & 2 != 0;
        let parent = parents
            .get(index)
            .copied()
            .flatten()
            .filter(|_| enabled && flags & 0x4000 != 0);
        Self {
            enabled,
            parent: parent.map(|i| i as u32),
            parent_world: parent
                .and_then(|i| crate::world::occlusion::node_world(tree, parents, i, None, inherit)),
        }
    }
}

/// One mesh object on the clip-out list.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClipOutModelMesh {
    pub flags: u16,
    pub facing_parent: Option<u32>,
    pub camera_bound: bool,

    /// The node, in the concatenated FSS order of the actor node tree.
    pub node: u32,
    /// The authored FPS sphere (FPS +0x1C..+0x28) through the SPF source chain,
    /// or the engine's (0, 0, 0, 1e6) for a mesh without a body.
    pub centre: [f32; 3],
    pub radius: f32,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClipOutModel {
    pub meshes: Vec<ClipOutModelMesh>,
}

/// A polygon object's sphere for an object with no FPS body.
pub const DEFAULT_RADIUS: f32 = 1.0e6;

impl ClipOutModel {
    /// Walks the handler's node records: a node is listed when it has an
    /// object, its SSF node type is 1 or 8, and the object's type id is not a
    /// shadow class, 0x110/0x111 (projected) or 0x120/0x121 (volume). Node
    /// objects exist for categories 0 and 2 only, and type 1 goes through the
    /// shadow branch on the SSF +0x1C bits 0x4080.
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        use lycoris_formats::{chain, ssf};
        let segments = chain::segments(package, 65_536)?;
        let mut meshes = Vec::new();
        let mut ordinal = 0u32;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, 65_536, 65_536)?;
            let base = ordinal;
            let hierarchy = tree.hierarchy().ok();
            for (index, node) in tree.nodes.iter().enumerate() {
                let node_index = ordinal;
                ordinal = ordinal.saturating_add(1);
                if !node.is_mesh() {
                    continue;
                }
                let flags = u32::from_le_bytes([
                    node.data[0x1c],
                    node.data[0x1d],
                    node.data[0x1e],
                    node.data[0x1f],
                ]);
                if crate::animation_shadow::shadow_class(node.node_type(), flags, false)
                    != crate::animation_shadow::ShadowClass::Ordinary
                {
                    continue;
                }
                let (centre, radius) = mesh_sphere(&tree, index, &segments);
                meshes.push(ClipOutModelMesh {
                    node: node_index,
                    flags: node.object_flags()?,
                    facing_parent: hierarchy
                        .as_ref()
                        .and_then(|h| h.parents[index])
                        .map(|n| base + n as u32),
                    camera_bound: node.uses_specified_camera(),
                    centre,
                    radius,
                });
            }
        }
        Ok(Self { meshes })
    }
}

/// The sphere a polygon object carries for a mesh node: its SPF source's FPS
/// body, or the (0, 0, 0, 1e6) default when there is none.
pub(crate) fn mesh_sphere(
    tree: &lycoris_formats::ssf::Tree<'_>,
    index: usize,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> ([f32; 3], f32) {
    use lycoris_formats::fps;
    let Some(segment) = tree
        .spf_attachment_source(index)
        .ok()
        .and_then(|source| tree.nodes.get(source))
        .and_then(|source| source.referenced_segment(segments).ok().flatten())
        .and_then(|segment| segments.get(segment))
        .filter(|segment| segment.magic == *b"FPS\0")
    else {
        return ([0.0; 3], DEFAULT_RADIUS);
    };
    match (
        fps::bounding_center(segment),
        fps::shadow_probe_y_offset(segment),
    ) {
        (Ok(centre), Ok(radius)) => (centre, radius),
        _ => ([0.0; 3], DEFAULT_RADIUS),
    }
}
