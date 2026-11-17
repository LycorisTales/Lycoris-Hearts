//! The connect dynamics' world lists as the session's trees fill them.

use super::{EventAssets, World};
use crate::{
    actors::{ACTOR_SLOTS, ActorId},
    dynamics::{
        Matrix, WorldCollider,
        tables::WorldNodes,
        world_lists::{WorldEntry, WorldLists, WorldTree},
    },
};
use lycoris_core::DiskIndex;
use std::{io, sync::Arc};

/// The world lists and every tree registered in them.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DynamicsWorldOwner {
    pub lists: WorldLists,
}

impl DynamicsWorldOwner {
    /// Heap bytes, on top of `size_of::<DynamicsWorldOwner>()`.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.lists.retained_bytes()
    }

    /// Take every map tree out; the models' trees stay until their actors let
    /// them go.
    pub fn remove_map_trees(&mut self) {
        let maps: Vec<WorldTree> = self
            .lists
            .trees
            .iter()
            .copied()
            .filter(|tree| matches!(tree, WorldTree::Map(_)))
            .collect();
        for tree in maps {
            self.lists.remove_tree(tree);
        }
    }
}

/// The displayed map's world-list matrices: the map, its collision count and
/// every entry's matrix, collisions then constraints.
type MapMatrices = (u32, usize, Vec<Option<Matrix>>);

impl World {
    /// Tree creation's world-list registration. A background slot's tree
    /// registers while a slot holds it, displayed or staged, and a model's tree
    /// while its actor has it attached; each leaves when nothing holds it.
    /// Never fails the Run: an unprepared tree is asked again next Run and an
    /// unreadable one registers nothing.
    pub(super) fn dynamics_world_stage(&mut self, assets: &mut dyn EventAssets) {
        let (displayed, staged) = self.held_map_trees();
        let mut index = 0;
        while index < self.dynamics_world.lists.trees.len() {
            let tree = self.dynamics_world.lists.trees[index];
            let held = match tree {
                WorldTree::Map(map) => displayed == Some(map) || staged.contains(&map),
                WorldTree::Actor { id, .. } => self.actor_world_tree(id) == Some(tree),
            };
            if held {
                index += 1;
            } else {
                self.dynamics_world.lists.remove_tree(tree);
            }
        }
        for map in displayed.into_iter().chain(staged) {
            let tree = WorldTree::Map(map);
            if !self.dynamics_world.lists.holds(tree) {
                let answer = assets.map_dynamics_world(map);
                self.register_world_tree(tree, answer);
            }
        }
        for slot in 0..ACTOR_SLOTS {
            let Some(id) = self.actors.id_at_index(slot) else {
                continue;
            };
            let Some(tree) = self.actor_world_tree(id) else {
                continue;
            };
            if self.dynamics_world.lists.holds(tree) {
                continue;
            }
            if let WorldTree::Actor { disk, selector, .. } = tree {
                let answer = assets.actor_dynamics_world(DiskIndex(disk), selector);
                self.register_world_tree(tree, answer);
            }
        }
    }

    /// The tree an actor's attached model registers under.
    fn actor_world_tree(&self, id: ActorId) -> Option<WorldTree> {
        let actor = self.actors.get(id).filter(|actor| actor.data_attached)?;
        let disk = actor.file.map(|file| file.disk)?;
        Some(WorldTree::Actor {
            id,
            disk: disk.0,
            selector: actor.modelling_selector,
        })
    }

    fn register_world_tree(
        &mut self,
        tree: WorldTree,
        answer: io::Result<Option<Arc<WorldNodes>>>,
    ) {
        match answer {
            Ok(Some(nodes)) => self.dynamics_world.lists.add_tree(tree, &nodes),
            Ok(None) => self.dynamics_world.lists.mark_tree(tree),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => {
                self.dynamics_world.lists.mark_tree(tree);
                self.note_once_dynamic(
                    format!("session.dynamics.world_tree:{tree:?}"),
                    "session.dynamics.world_tree",
                    format!(
                        "the {tree:?} tree's world-list colliders and constraints could not be \
                         read ({error}); it registers none and the session continues"
                    ),
                    Some(0x23),
                );
            }
        }
    }

    /// The world lists with each entry's world-with-pivot matrix this Run. The
    /// displayed map's and the attached models' entries resolve; a staged
    /// map's entries and any entry whose matrix has no answer are holes.
    pub(super) fn dynamics_world_inputs(
        &mut self,
        assets: &mut dyn EventAssets,
        collisions: &mut Vec<Option<WorldCollider>>,
        constraints: &mut Vec<Option<WorldCollider>>,
    ) {
        let map = self.displayed_world_matrices(assets);
        let lists = self.dynamics_world.lists.clone();
        collisions.clear();
        for entry in &lists.collisions {
            let resolved = self.world_collider(assets, entry.as_ref(), map.as_ref(), false);
            collisions.push(resolved);
        }
        constraints.clear();
        for entry in &lists.constraints {
            let resolved = self.world_collider(assets, entry.as_ref(), map.as_ref(), true);
            constraints.push(resolved);
        }
    }

    fn displayed_world_matrices(&mut self, assets: &mut dyn EventAssets) -> Option<MapMatrices> {
        let map = self.map.displayed?;
        if !self.dynamics_world.lists.holds(WorldTree::Map(map)) {
            return None;
        }
        let nodes = assets.map_dynamics_world(map).ok().flatten()?;
        let day = self.map.background_phase().ok()?;
        // A copy of the pose state: this query must not move the map's own
        // retained channels.
        let mut scratch = self.map.background_pose.clone();
        let frame = self.map.animation.evaluated_frame();
        let matrices = assets
            .map_dynamics_world_matrices(
                map,
                frame,
                day,
                &self.map.object_animation.frames,
                &mut scratch,
            )
            .ok()
            .flatten()?;
        Some((map, nodes.collisions.len(), matrices))
    }

    fn world_collider(
        &mut self,
        assets: &mut dyn EventAssets,
        entry: Option<&WorldEntry>,
        map: Option<&MapMatrices>,
        constraint: bool,
    ) -> Option<WorldCollider> {
        let entry = entry?;
        let matrix = match entry.tree {
            WorldTree::Map(owner) => {
                let (displayed, collisions, matrices) = map?;
                if owner != *displayed {
                    return None;
                }
                let ordinal = usize::from(entry.ordinal);
                let index = if constraint {
                    collisions + ordinal
                } else {
                    ordinal
                };
                matrices.get(index).copied().flatten()?
            }
            WorldTree::Actor { id, .. } => {
                let matrix = self.actor_node_matrix(assets, id, &entry.node.name);
                matrix.ok().flatten()?
            }
        };
        Some(WorldCollider {
            spec: entry.node.spec,
            matrix,
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/dynamics_world/tests.rs"]
mod tests;
