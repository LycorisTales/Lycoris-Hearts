//! The model facts CCharaDispManager::MakeClipOutList (USA 291E80) reads
//! from a character's SSF handler: which node objects go on the clip-out
//! list, and the bounding sphere ViewFrustumCulling (1F3DA0) tests each by.
use std::io;

/// One mesh object MakeClipOutList lists.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClipOutModelMesh {
    /// The node, in the concatenated FSS order of the actor node tree.
    pub node: u32,
    /// The authored FPS sphere (+0x1C..+0x28) through the SPF source chain,
    /// or the engine's (0, 0, 0, 1e6) for a mesh without a body.
    pub centre: [f32; 3],
    pub radius: f32,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClipOutModel {
    pub meshes: Vec<ClipOutModelMesh>,
}

/// CPolygonObject's sphere for an object with no FPS body.
pub const DEFAULT_RADIUS: f32 = 1.0e6;

impl ClipOutModel {
    /// MakeClipOutList's walk of the handler's node records (291EE8..291F40):
    /// an object exists (+0x08), the SSF node type (+0x0F) is 1 or 8, and the
    /// object's type id (+0x6E) is not a shadow class, 0x110/0x111
    /// (projected) or 0x120/0x121 (volume). CreateTree builds node objects
    /// for categories 0 and 2 only, and dispatches type 1 through the shadow
    /// branch on the SSF+0x1C bits 0x4080 (USA 23AB20..23AC98).
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        use lycoris_formats::{chain, ssf};
        let segments = chain::segments(package, 65_536)?;
        let mut meshes = Vec::new();
        let mut ordinal = 0u32;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = ssf::parse(segment, 65_536, 65_536)?;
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
                    centre,
                    radius,
                });
            }
        }
        Ok(Self { meshes })
    }
}

/// The sphere CPolygonObject carries for a mesh node: its SPF source's FPS
/// body, or the (0, 0, 0, 1e6) default when there is none.
fn mesh_sphere(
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
