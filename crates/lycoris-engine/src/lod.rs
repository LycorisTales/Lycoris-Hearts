//! LOD groups: each Run the camera picks one level of a group's members to
//! draw; every other member keeps draw bit 0x08.
use crate::dynamics::Matrix;
use lycoris_formats::{chain, ssf};
use std::io;

/// The `LGRP` record's range slots: count, then `min[8]`, then `max[8]`.
pub const LGRP_LEVEL_SLOTS: usize = 8;

/// A group holds at most 64 members.
pub const LOD_MEMBER_SLOTS: usize = 64;

/// One LOD group as tree creation leaves it.
#[derive(Debug, Clone, PartialEq)]
pub struct LodGroup {
    pub node_index: u32,
    /// The group's created local position: its authored position plus its
    /// first member's. The run takes it through the view matrix as if it were
    /// a world point.
    pub point: [f32; 3],
    /// The record's `[min, max)` screen ratios, at most eight.
    pub ranges: Vec<(f32, f32)>,
    /// One member list per authored child, in the member walk's pre-order.
    pub levels: Vec<Vec<u32>>,
    /// Members past the 64 slots: hidden at creation and never shown.
    pub never_shown: Vec<u32>,
}

impl LodGroup {
    /// The level the camera shows: `point`'s view depth `z` gives the ratio
    /// `640 / z` (8.0 when `z <= 1`); the first range with
    /// `min <= ratio < max`, else level 0. A level past the children has no
    /// members.
    #[must_use]
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    pub fn select(&self, view: &Matrix, point: [f32; 3]) -> usize {
        let row = view[2];
        let depth = ((row[0] * point[0] + row[1] * point[1]) + row[2] * point[2]) + row[3];
        let ratio = if depth <= 1.0 { 8.0 } else { 640.0 / depth };
        self.ranges
            .iter()
            .position(|&(min, max)| min <= ratio && !(max <= ratio))
            .unwrap_or(0)
    }

    /// Heap bytes the group retains.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.ranges.capacity() * std::mem::size_of::<(f32, f32)>()
            + self.levels.capacity() * std::mem::size_of::<Vec<u32>>()
            + self
                .levels
                .iter()
                .map(|level| level.capacity() * std::mem::size_of::<u32>())
                .sum::<usize>()
            + self.never_shown.capacity() * std::mem::size_of::<u32>()
    }
}

/// Every category-1 type-7 node whose segment is a `PRGL` (the "LGRP" word,
/// byte-reversed) record, in node order. `scene` is the package `segments`
/// index; the record's words are read from it past the segment's end.
/// `point` gives a node's created local position.
pub fn groups(
    tree: &ssf::Tree<'_>,
    segments: &[chain::Segment<'_>],
    scene: &[u8],
    mut point: impl FnMut(usize) -> io::Result<[f32; 3]>,
) -> io::Result<Vec<LodGroup>> {
    let mut groups = Vec::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        if node.category() != 1 || node.node_type() != 7 {
            continue;
        }
        let Some(segment) = node.referenced_segment(segments)? else {
            continue;
        };
        let segment = &segments[segment];
        if segment.magic != *b"PRGL" {
            continue;
        }
        let ranges = record_ranges(scene, segment.offset.saturating_add(16))?;
        let mut members = Vec::new();
        let mut never_shown = Vec::new();
        let mut boundaries = vec![0];
        for child in tree.child_array(index) {
            walk_members(tree, child, &mut members, &mut never_shown, 0)?;
            boundaries.push(members.len());
        }
        let levels = boundaries
            .windows(2)
            .map(|range| members[range[0]..range[1]].to_vec())
            .collect();
        groups.try_reserve(1).map_err(io::Error::other)?;
        groups.push(LodGroup {
            node_index: u32::try_from(index).map_err(io::Error::other)?,
            point: point(index)?,
            ranges,
            levels,
            never_shown,
        });
    }
    Ok(groups)
}

/// The record's signed count (none when not positive, at most eight), then
/// `min[i]` at `+0x04` and `max[i]` at `+0x24`. A word past the scene's end
/// ends the ranges there.
fn record_ranges(scene: &[u8], start: usize) -> io::Result<Vec<(f32, f32)>> {
    let word = |offset: usize| {
        let at = start.checked_add(offset)?;
        let bytes = scene.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let count = word(0)
        .and_then(|count| usize::try_from(count as i32).ok())
        .unwrap_or(0)
        .min(LGRP_LEVEL_SLOTS);
    let mut ranges = Vec::new();
    ranges.try_reserve_exact(count).map_err(io::Error::other)?;
    for level in 0..count {
        let (Some(min), Some(max)) = (word(4 + 4 * level), word(0x24 + 4 * level)) else {
            break;
        };
        ranges.push((f32::from_bits(min), f32::from_bits(max)));
    }
    Ok(ranges)
}

/// The member walk: a modifier (category 0/2, types 0x40..0x47) stops the walk
/// with its subtree; any other node joins (up to 64) and the walk recurses
/// over its authored child array.
fn walk_members(
    tree: &ssf::Tree<'_>,
    index: usize,
    members: &mut Vec<u32>,
    never_shown: &mut Vec<u32>,
    depth: usize,
) -> io::Result<()> {
    // The game's walk has no guard; a cyclic child list would never end.
    if depth > tree.nodes.len() {
        return Ok(());
    }
    let Some(node) = tree.nodes.get(index) else {
        return Ok(());
    };
    if matches!(node.category(), 0 | 2) && (0x40..=0x47).contains(&node.node_type()) {
        return Ok(());
    }
    let id = u32::try_from(index).map_err(io::Error::other)?;
    if members.len() < LOD_MEMBER_SLOTS {
        members.try_reserve(1).map_err(io::Error::other)?;
        members.push(id);
    } else {
        never_shown.try_reserve(1).map_err(io::Error::other)?;
        never_shown.push(id);
    }
    for child in tree.child_array(index) {
        walk_members(tree, child, members, never_shown, depth + 1)?;
    }
    Ok(())
}

/// Draw bit 0x08 of one tree's LOD group members and each group's selected
/// level. `serial` names the slot resource whose tree created them.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LodMembers {
    serial: u64,
    selected: Vec<Option<u32>>,
    /// Sorted, each node once.
    hidden: Vec<u32>,
}

impl LodMembers {
    /// The tree as created: every member hidden and no level selected.
    pub fn new(serial: u64, groups: &[LodGroup]) -> io::Result<Self> {
        let mut selected = Vec::new();
        selected
            .try_reserve_exact(groups.len())
            .map_err(io::Error::other)?;
        selected.resize(groups.len(), None);
        Ok(Self {
            serial,
            selected,
            hidden: created_hidden(groups)?,
        })
    }

    /// One Run of every group in node order. Without a camera nothing
    /// changes. `points` (one per group) replaces the created points. A
    /// changed level hides the old level's members, then shows the new one's.
    pub fn run(
        &mut self,
        groups: &[LodGroup],
        view: Option<&Matrix>,
        points: Option<&[[f32; 3]]>,
    ) -> io::Result<()> {
        let Some(view) = view else {
            return Ok(());
        };
        if self.selected.len() != groups.len() {
            *self = Self::new(self.serial, groups)?;
        }
        for (index, (group, stored)) in groups.iter().zip(self.selected.iter_mut()).enumerate() {
            let point = points
                .and_then(|points| points.get(index))
                .copied()
                .unwrap_or(group.point);
            let level = u32::try_from(group.select(view, point)).map_err(io::Error::other)?;
            if *stored == Some(level) {
                continue;
            }
            if let Some(old) = stored.and_then(|old| group.levels.get(old as usize)) {
                let more = old.len();
                self.hidden.try_reserve(more).map_err(io::Error::other)?;
                for &node in old {
                    if let Err(at) = self.hidden.binary_search(&node) {
                        self.hidden.insert(at, node);
                    }
                }
            }
            if let Some(new) = group.levels.get(level as usize) {
                for node in new {
                    if let Ok(at) = self.hidden.binary_search(node) {
                        self.hidden.remove(at);
                    }
                }
            }
            *stored = Some(level);
        }
        Ok(())
    }

    #[must_use]
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Each group's selected level; None before its first Run with a camera.
    #[must_use]
    pub fn selected(&self) -> &[Option<u32>] {
        &self.selected
    }

    /// The node carries bit 0x08.
    #[must_use]
    pub fn hidden(&self, node: u32) -> bool {
        self.hidden.binary_search(&node).is_ok()
    }

    /// Every node carrying bit 0x08, sorted.
    #[must_use]
    pub fn hidden_nodes(&self) -> &[u32] {
        &self.hidden
    }

    /// Heap bytes the state retains.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.selected.capacity() * std::mem::size_of::<Option<u32>>()
            + self.hidden.capacity() * std::mem::size_of::<u32>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for level in &self.selected {
            fold(level.unwrap_or(u32::MAX));
        }
        fold(self.hidden.len() as u32);
        for &node in &self.hidden {
            fold(node);
        }
    }
}

/// Every level member and every member past the 64 slots, sorted.
fn created_hidden(groups: &[LodGroup]) -> io::Result<Vec<u32>> {
    let count = groups
        .iter()
        .map(|group| group.levels.iter().map(Vec::len).sum::<usize>() + group.never_shown.len())
        .sum();
    let mut hidden = Vec::new();
    hidden.try_reserve_exact(count).map_err(io::Error::other)?;
    for group in groups {
        for level in &group.levels {
            hidden.extend_from_slice(level);
        }
        hidden.extend_from_slice(&group.never_shown);
    }
    hidden.sort_unstable();
    hidden.dedup();
    Ok(hidden)
}

/// Tree creation left `node` hidden: a level member or a member past a
/// group's 64 slots.
#[must_use]
pub fn initially_hidden(groups: &[LodGroup], node: u32) -> bool {
    groups.iter().any(|group| {
        group.levels.iter().any(|level| level.contains(&node)) || group.never_shown.contains(&node)
    })
}

/// The members carrying bit 0x08: the state's, or the creation set when the
/// tree has no state yet.
#[must_use]
pub fn hidden_nodes(state: Option<&LodMembers>, groups: &[LodGroup]) -> Vec<u32> {
    match state {
        Some(state) => state.hidden.clone(),
        None => created_hidden(groups).unwrap_or_default(),
    }
}

#[cfg(test)]
#[path = "../tests/unit/lod/tests.rs"]
mod tests;
