//! Ordinary renderer binding for one map tree; root/scale policy are explicit.
use crate::{
    assembly::{AttachmentSource, BoundRenderer},
    terrain_scene::{RuntimeRoot, StaticTerrainScene},
    transform::ScaleFlagMode,
};
use lycoris_formats::{chain::Segment, ssf};
use std::io;

/// Persistent preparation result. All nine payloads stay owned, including
/// scripts, landscape, animation and sound not yet attached by the runtime.
pub struct PreparedBackground {
    pub archive: crate::map_archive::PreparedMapArchive,
    pub attachments: [Option<Vec<u8>>; 9],
    pub trees: Vec<PreparedMapScene>,
}

impl PreparedBackground {
    pub fn prepare(
        archive: crate::map_archive::PreparedMapArchive,
        output_limit: usize,
        node_limit: usize,
        mode: ScaleFlagMode,
        mut root: impl FnMut(usize) -> io::Result<(RuntimeRoot, u64)>,
    ) -> io::Result<Self> {
        let attachments = archive.decode_attachments(output_limit)?;
        let mut trees = Vec::new();
        if let Some(bytes) = attachments[2].as_deref() {
            let segments = lycoris_formats::chain::segments(bytes, node_limit)?;
            for (index, _) in segments
                .iter()
                .enumerate()
                .filter(|(_, segment)| segment.magic == *b"FSS\0")
            {
                let (runtime_root, generation) = root(index)?;
                let tree = PreparedMapScene::from_tree(
                    &segments,
                    index,
                    runtime_root,
                    mode,
                    generation,
                    node_limit,
                )?;
                trees.try_reserve(1).map_err(io::Error::other)?;
                trees.push(tree);
            }
        }
        Ok(Self {
            archive,
            attachments,
            trees,
        })
    }
}

pub struct PreparedMapScene {
    pub scene: StaticTerrainScene,
    pub renderer_sources: Vec<AttachmentSource>,
    pub authored_nodes: usize,
}

impl PreparedMapScene {
    pub fn from_tree(
        segments: &[Segment<'_>],
        tree_segment: usize,
        root: RuntimeRoot,
        mode: ScaleFlagMode,
        generation: u64,
        node_limit: usize,
    ) -> io::Result<Self> {
        let segment = segments
            .get(tree_segment)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing map tree"))?;
        let tree = ssf::parse(segment, node_limit, node_limit)?;
        let mut renderer_sources = Vec::new();
        let mut required = Vec::new();
        for (node_index, node) in tree.nodes.iter().enumerate() {
            if matches!(node.category(), 0 | 2)
                && node.node_type() == 1
                && node.shadow_flags()? == 0
                && !node.suppresses_spf_attach()?
            {
                renderer_sources.try_reserve(1).map_err(io::Error::other)?;
                required.try_reserve(1).map_err(io::Error::other)?;
                renderer_sources.push(AttachmentSource {
                    tree_segment,
                    node: node_index,
                });
                required.push(node_index);
            }
        }
        let scene =
            StaticTerrainScene::from_tree(&tree, root, mode, generation, node_limit, &required)?;
        for source in &renderer_sources {
            BoundRenderer::bind_source(*source, segments, &scene, 0)?;
        }
        Ok(Self {
            scene,
            renderer_sources,
            authored_nodes: tree.nodes.len(),
        })
    }
}
