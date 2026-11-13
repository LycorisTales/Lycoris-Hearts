use crate::commands::actor_requests::AutoRateChannel;
use lycoris_formats::{chain, ssf};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AutoRateNodeClass {
    /// An independently allocated model renderer or particle engine.
    Renderer,
    /// The per-id overload makes no single-object call for this class.
    Ignored,
    /// A possible One target whose runtime renderer binding is unqualified.
    Unqualified { category: u8, node_type: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoRateModelNode {
    pub name: [u8; 16],
    pub class: AutoRateNodeClass,
    pub node_type: u8,
    pub category: u8,
    pub parent: Option<u32>,

    pub children: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AutoRateModelLayout {
    pub nodes: Vec<AutoRateModelNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoRateSelectionGap {
    pub ordinal: u32,
    pub category: u8,
    pub node_type: u8,
}

impl AutoRateModelLayout {
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        let mut nodes = Vec::new();
        for segment in chain::segments(package, 65_536)?
            .into_iter()
            .filter(|segment| segment.magic == *b"FSS\0")
        {
            Self::push_segment(&mut nodes, &segment)?;
        }
        Ok(Self { nodes })
    }

    /// One FSS tree alone, in the entry order of the scene handler built over
    /// it: the background's map scene handler that command 0x4D's by-name
    /// overloads walk.
    pub fn from_segment(segment: &chain::Segment<'_>) -> io::Result<Self> {
        let mut nodes = Vec::new();
        Self::push_segment(&mut nodes, segment)?;
        Ok(Self { nodes })
    }

    /// Heap bytes of the node rows and their child lists.
    pub fn retained_bytes(&self) -> usize {
        self.nodes.capacity() * std::mem::size_of::<AutoRateModelNode>()
            + self
                .nodes
                .iter()
                .map(|node| node.children.capacity() * std::mem::size_of::<u32>())
                .sum::<usize>()
    }

    fn push_segment(
        nodes: &mut Vec<AutoRateModelNode>,
        segment: &chain::Segment<'_>,
    ) -> io::Result<()> {
        let tree = ssf::parse(segment, 65_536, 65_536)?;
        let hierarchy = tree.hierarchy()?;
        let base = nodes.len();
        nodes
            .try_reserve(tree.nodes.len())
            .map_err(io::Error::other)?;
        for (local, node) in tree.nodes.into_iter().enumerate() {
            let category = node.category();
            let node_type = node.node_type();
            let class = match (category, node_type) {
                (0 | 2, 1 | 8 | 10) => AutoRateNodeClass::Renderer,
                (_, 8 | 1 | 10) => AutoRateNodeClass::Unqualified {
                    category,
                    node_type,
                },
                _ => AutoRateNodeClass::Ignored,
            };
            let mut name = [0u8; 16];
            if let Some(raw) = node.name {
                for (out, byte) in name.iter_mut().zip(raw.iter()) {
                    *out = *byte;
                }
            }
            let parent = hierarchy.parents[local].map(|parent| (base + parent) as u32);
            let child_offset = u16::from_le_bytes(node.data[2..4].try_into().unwrap()) as usize;
            let child_start = child_offset
                .checked_add(if tree.flags & 1 != 0 { 16 } else { 0 })
                .ok_or_else(|| io::Error::other("FSS child array offset overflow"))?;

            let child_base = node
                .offset
                .checked_add(child_start)
                .ok_or_else(|| io::Error::other("FSS child array offset overflow"))?;

            let raw_count: [u8; 2] = node.data[12..14].try_into().unwrap();
            let count = i16::from_le_bytes(raw_count);
            if count < 0 {
                return Err(io::Error::other("negative FSS child count"));
            }
            let mut children = Vec::new();
            for ordinal in 0..count as usize {
                let at = child_base
                    .checked_add(ordinal * 4)
                    .ok_or_else(|| io::Error::other("FSS child array offset overflow"))?;
                let raw: [u8; 4] = segment
                    .data
                    .get(at..at + 4)
                    .ok_or_else(|| io::Error::other("FSS child array outside segment"))?
                    .try_into()
                    .unwrap();
                let child = u32::from_le_bytes(raw) as usize;
                // The child list goes to the walk as it is; the
                // child's own parent word is never compared with it, so a
                // modded tree whose list and parent words disagree still walks
                // its list. An index past the node array names no node.
                if child >= hierarchy.parents.len() {
                    continue;
                }
                children.push((base + child) as u32);
            }
            nodes.push(AutoRateModelNode {
                name,
                class,
                node_type,
                category,
                parent,
                children,
            });
        }
        Ok(())
    }

    /// Compatibility selector for colour-rate callers; use `select_for` when
    /// the channel is available, because palette morph excludes type10.
    pub fn select(&self, name: [u8; 16], flags: u32) -> Result<Vec<u32>, AutoRateSelectionGap> {
        self.select_for(name, flags, AutoRateChannel::ColorRate)
    }

    /// Name prefix/inversion followed by each selected entry's per-id single-object
    /// interface. Bit25 recursively visits children in source order, retaining
    /// duplicate visits when selectors overlap, as the game's repeated calls do.
    pub fn select_for(
        &self,
        name: [u8; 16],
        flags: u32,
        channel: AutoRateChannel,
    ) -> Result<Vec<u32>, AutoRateSelectionGap> {
        if channel == AutoRateChannel::Scale {
            return self.select_visibility(name, flags);
        }
        let length = name.iter().position(|byte| *byte == 0).unwrap_or(16);
        let inverse = flags & 0x0400_0000 != 0;
        if length == 0 && inverse {
            return Ok(Vec::new());
        }
        // A NULL/empty name walks every entry without recursing.
        let flags = if length == 0 {
            flags & !0x0200_0000
        } else {
            flags
        };
        let mut selected = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            // Named overload skips nonzero entry byte and source types outside
            // this literal set before testing the prefix.
            if !matches!(node.node_type, 0 | 1 | 8 | 9 | 10) {
                continue;
            }
            let hit = length == 0 || node.name[..length] == name[..length];
            if hit == inverse {
                continue;
            }
            self.visit(index, flags, channel, &mut selected)?;
        }
        Ok(selected)
    }

    /// Visibility per id requires a handler entry with an object before both
    /// the single and the recursive child visits. A type-10 engine with no
    /// target skips the single visit but still visits children; the World
    /// resolves that runtime pointer.
    pub fn select_visibility(
        &self,
        name: [u8; 16],
        flags: u32,
    ) -> Result<Vec<u32>, AutoRateSelectionGap> {
        let length = name.iter().position(|byte| *byte == 0).unwrap_or(16);
        let inverse = flags & 0x0400_0000 != 0;
        if length == 0 && inverse {
            return Ok(Vec::new());
        }
        let mut selected = Vec::new();
        let per_id_flags = if length == 0 {
            flags & !0x0200_0000
        } else {
            flags
        };
        for (index, node) in self.nodes.iter().enumerate() {
            if !matches!(node.node_type, 0 | 1 | 8 | 9 | 10) {
                continue;
            }
            let hit = length == 0 || node.name[..length] == name[..length];
            if hit == inverse {
                continue;
            }
            self.visit_visibility(index, per_id_flags, &mut selected)?;
        }
        Ok(selected)
    }

    fn visit_visibility(
        &self,
        index: usize,
        flags: u32,
        selected: &mut Vec<u32>,
    ) -> Result<(), AutoRateSelectionGap> {
        let node = &self.nodes[index];
        if (64..=71).contains(&node.node_type) {
            return Ok(());
        }

        let has_object = match (node.category, node.node_type) {
            (3, _) | (1, 4 | 7) => true,
            (0 | 2, 1..=32) if !matches!(node.node_type, 4 | 7) => true,
            (0 | 2, _) | (1, _) => false,
            (category, node_type) => {
                return Err(AutoRateSelectionGap {
                    ordinal: index as u32,
                    category,
                    node_type,
                });
            }
        };
        if !has_object {
            return Ok(());
        }
        selected.push(index as u32);
        if flags & 0x0200_0000 != 0 {
            for &child in &node.children {
                self.visit_visibility(child as usize, flags, selected)?;
            }
        }
        Ok(())
    }

    fn visit(
        &self,
        index: usize,
        flags: u32,
        channel: AutoRateChannel,
        selected: &mut Vec<u32>,
    ) -> Result<(), AutoRateSelectionGap> {
        let node = &self.nodes[index];
        if (64..=71).contains(&node.node_type) {
            return Ok(());
        }
        let one = match channel {
            AutoRateChannel::PaletteMorph => matches!(node.node_type, 1 | 8),
            AutoRateChannel::ColorRate | AutoRateChannel::Transparent => {
                matches!(node.node_type, 1 | 8 | 10)
            }
            _ => false,
        };
        if one {
            match node.class {
                AutoRateNodeClass::Renderer => selected.push(index as u32),
                AutoRateNodeClass::Ignored => {}
                AutoRateNodeClass::Unqualified {
                    category,
                    node_type,
                } => {
                    return Err(AutoRateSelectionGap {
                        ordinal: index as u32,
                        category,
                        node_type,
                    });
                }
            }
        }
        if flags & 0x0200_0000 != 0 {
            for &child in &node.children {
                self.visit(child as usize, flags, channel, selected)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/auto_rate_named/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/auto_rate_named/channel_tests.rs"]
mod channel_tests;
