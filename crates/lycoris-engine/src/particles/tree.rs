use crate::{animation_driver::TRACK_NAME_BYTES, dynamics};
use lycoris_formats::{chain, ssf};
use std::io;

/// Segments one package chain may carry, and nodes one FSS segment may
/// declare. Both are the provider's own limits, restated so a malformed
/// package is refused rather than walked unbounded.
const SEGMENT_LIMIT: usize = 65_536;
const NODE_LIMIT: usize = 65_536;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn hierarchy(package: &[u8]) -> io::Result<Hierarchy> {
    let segments = chain::segments(package, SEGMENT_LIMIT)?;
    let mut names: Vec<[u8; TRACK_NAME_BYTES]> = Vec::new();
    let mut channels: Vec<dynamics::NodeChannels> = Vec::new();
    let mut parents: Vec<Option<u32>> = Vec::new();
    let mut attributes: Vec<u32> = Vec::new();
    let mut base = 0usize;
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
        let hierarchy = tree.hierarchy()?;
        names
            .try_reserve(tree.nodes.len())
            .map_err(io::Error::other)?;
        channels
            .try_reserve(tree.nodes.len())
            .map_err(io::Error::other)?;
        parents
            .try_reserve(tree.nodes.len())
            .map_err(io::Error::other)?;
        attributes
            .try_reserve(tree.nodes.len())
            .map_err(io::Error::other)?;
        for (index, node) in tree.nodes.iter().enumerate() {
            let local = node.local_transform()?;
            let pivot = node.pivot_transform()?;
            channels.push(dynamics::NodeChannels {
                position: local.position,
                rotation: local.rotation,
                scale: local.scale,
                pivot: scaled_rows(pivot.rotation, pivot.position, pivot.scale),

                runtime_root: node.category() == 3,
            });
            let mut name = [0u8; TRACK_NAME_BYTES];
            if let Some(source) = node.name {
                for (slot, byte) in name.iter_mut().zip(source.iter().take(TRACK_NAME_BYTES)) {
                    *slot = *byte;
                }
            }
            names.push(name);
            attributes.push(node.attributes()?);
            let parent = match hierarchy.parents[index] {
                Some(parent) => {
                    let absolute = base
                        .checked_add(parent)
                        .ok_or_else(|| invalid("FSS parent index overflow".to_owned()))?;
                    Some(u32::try_from(absolute).map_err(io::Error::other)?)
                }
                None => None,
            };
            parents.push(parent);
        }
        base += tree.nodes.len();
    }
    if names.is_empty() {
        return Err(invalid(
            "CreateTree 0x0024EC50 found no FSS segment in this package".to_owned(),
        ));
    }
    Ok((names, channels, parents, attributes))
}

/// One package's node names, authored channels, parents and raw attributes, in
/// the concatenated FSS node order [`hierarchy`] documents.
pub type Hierarchy = (
    Vec<[u8; TRACK_NAME_BYTES]>,
    Vec<dynamics::NodeChannels>,
    Vec<Option<u32>>,
    Vec<u32>,
);

fn scaled_rows(rotation: [f32; 4], position: [f32; 3], scale: [f32; 3]) -> dynamics::Matrix {
    let mut rows = dynamics::quaternion_rows(rotation, position);
    for row in rows.iter_mut().take(3) {
        for (value, scale) in row.iter_mut().take(3).zip(scale) {
            *value *= scale;
        }
    }
    rows
}
