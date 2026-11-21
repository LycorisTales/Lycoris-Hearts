//! The engine-wide world collision and world constraint lists. Every tree adds
//! its unclaimed colliders and point constraints when it is created and takes
//! them out when it is destroyed.

use super::tables::{WorldNode, WorldNodes};
use crate::actors::ActorId;

/// Entries one world list holds; a tree's entries past it are dropped.
pub const WORLD_LIST_CAPACITY: usize = 64;

/// A tree that registers world-list entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WorldTree {
    /// A background slot's map tree, one per distinct map held.
    Map(u32),
    /// A character's model tree.
    Actor {
        id: ActorId,
        disk: u32,
        selector: Option<u8>,
    },
}

/// One world-list entry.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldEntry {
    pub tree: WorldTree,
    /// The entry's index in its tree's own list.
    pub ordinal: u16,
    pub node: WorldNode,
}

/// Both lists. A hole is a deleted entry the next add fills; a list never
/// ends in a hole.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorldLists {
    pub collisions: Vec<Option<WorldEntry>>,
    pub constraints: Vec<Option<WorldEntry>>,
    /// Every registered tree, including those that added nothing, so a tree
    /// is asked once.
    pub trees: Vec<WorldTree>,
}

impl WorldLists {
    #[must_use]
    pub fn holds(&self, tree: WorldTree) -> bool {
        self.trees.contains(&tree)
    }

    /// Register a tree's nodes, collisions and constraints each in tree order.
    pub fn add_tree(&mut self, tree: WorldTree, nodes: &WorldNodes) {
        if self.holds(tree) {
            return;
        }
        self.trees.push(tree);
        add(&mut self.collisions, tree, &nodes.collisions);
        add(&mut self.constraints, tree, &nodes.constraints);
    }

    /// Register a tree that adds nothing.
    pub fn mark_tree(&mut self, tree: WorldTree) {
        if !self.holds(tree) {
            self.trees.push(tree);
        }
    }

    /// Take a tree's entries out and forget the tree.
    pub fn remove_tree(&mut self, tree: WorldTree) {
        self.trees.retain(|held| *held != tree);
        remove(&mut self.collisions, tree);
        remove(&mut self.constraints, tree);
    }

    /// Heap bytes, on top of `size_of::<WorldLists>()`.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        let entries = self.collisions.capacity() + self.constraints.capacity();
        entries * std::mem::size_of::<Option<WorldEntry>>()
            + self.trees.capacity() * std::mem::size_of::<WorldTree>()
    }
}

/// Each node fills the first hole, else goes on the end while the list has
/// room.
fn add(list: &mut Vec<Option<WorldEntry>>, tree: WorldTree, nodes: &[WorldNode]) {
    for (ordinal, node) in nodes.iter().enumerate() {
        let entry = WorldEntry {
            tree,
            ordinal: u16::try_from(ordinal).unwrap_or(u16::MAX),
            node: *node,
        };
        if let Some(hole) = list.iter_mut().find(|slot| slot.is_none()) {
            *hole = Some(entry);
        } else if list.len() < WORLD_LIST_CAPACITY {
            list.push(Some(entry));
        }
    }
}

/// Clearing an entry leaves a hole; clearing the last one trims every hole
/// at the end.
fn remove(list: &mut Vec<Option<WorldEntry>>, tree: WorldTree) {
    for slot in list.iter_mut() {
        if slot.is_some_and(|entry| entry.tree == tree) {
            *slot = None;
        }
    }
    while list.last().is_some_and(Option::is_none) {
        list.pop();
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dynamics/world_lists_tests.rs"]
mod tests;
