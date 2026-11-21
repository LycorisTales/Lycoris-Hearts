//! The LOD groups' Run: each held tree's groups pick the level this Run's
//! camera shows and move draw bit 0x08 between their members.
use super::{EventAssets, World};
use crate::{
    background::VisibilityTree,
    lod::{self, LodGroup, LodMembers},
};
use std::collections::BTreeMap;

impl World {
    /// Every held tree's groups in node order. A tree whose resource changed
    /// starts again from its creation bits; without a camera nothing changes.
    pub(super) fn run_lod_groups(&mut self, assets: &mut dyn EventAssets) {
        let held = self.held_map_resources();
        self.map.lod_members.retain(|map, members| {
            held.iter()
                .any(|resource| resource.map == *map && resource.serial == members.serial())
        });
        let view = self
            .camera_system
            .frame
            .as_ref()
            .map(|frame| crate::dynamics::inverse_rotate(&frame.world));
        for resource in held {
            let map = resource.map;
            let tree = match assets.background_visibility_tree(map) {
                Ok(Some(tree)) => tree,
                Ok(None) => continue,
                Err(error) => {
                    self.note_lod(
                        map,
                        "session.lod.tree",
                        format!("map {map}'s tree could not be read for its LOD groups ({error})"),
                    );
                    continue;
                }
            };
            let groups = tree.lod_groups();
            if groups.is_empty() {
                continue;
            }
            let points = if view.is_some() && self.map.displayed == Some(map) {
                self.lod_points(assets, map, groups)
            } else {
                None
            };
            if !self.map.lod_members.contains_key(&map) {
                match LodMembers::new(resource.serial, groups) {
                    Ok(members) => {
                        self.map.lod_members.insert(map, members);
                    }
                    Err(error) => {
                        self.note_lod_refused(map, &error);
                        continue;
                    }
                }
            }
            let ran = match self.map.lod_members.get_mut(&map) {
                Some(members) => members.run(groups, view.as_ref(), points.as_deref()),
                None => Ok(()),
            };
            if let Err(error) = ran {
                self.note_lod_refused(map, &error);
            }
        }
    }

    /// The displayed map's group points as this Run's background sampling
    /// left them; None keeps the created points.
    fn lod_points(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
        groups: &[LodGroup],
    ) -> Option<Vec<[f32; 3]>> {
        let day = self.map.background_phase().ok()?;
        let nodes: Vec<u32> = groups.iter().map(|group| group.node_index).collect();
        let mut scratch = self.map.background_pose.clone();
        let sampled = assets.background_node_positions(
            map,
            &nodes,
            self.map.animation.evaluated_frame(),
            day,
            &self.map.object_animation.frames,
            &mut scratch,
        );
        match sampled {
            Ok(points) => points,
            Err(error) => {
                self.note_lod(
                    map,
                    "session.lod.points",
                    format!("map {map}'s LOD group points could not be sampled ({error})"),
                );
                None
            }
        }
    }

    /// A refused Run leaves the members' bits as they were.
    fn note_lod_refused(&mut self, map: u32, error: &std::io::Error) {
        self.note_lod(
            map,
            "session.lod.run",
            format!("map {map}'s LOD groups could not run ({error})"),
        );
    }

    /// One note per map and code.
    fn note_lod(&mut self, map: u32, code: &'static str, message: String) {
        self.note_once_dynamic(format!("{code}:{map}"), code, message, None);
    }

    /// The LOD state of the tree that holds `map` now; None before its first
    /// Run or once its resource changed.
    pub(crate) fn lod_state(&self, map: u32) -> Option<&LodMembers> {
        let resource = self.held_map_resource(map)?;
        self.map
            .lod_members
            .get(&map)
            .filter(|members| members.serial() == resource.serial)
    }

    /// The object carries bit 0x08: the state's bit, or its creation bit when
    /// the tree has not run yet.
    pub(crate) fn lod_member_hidden(&self, map: u32, tree: &VisibilityTree, node: u32) -> bool {
        match self.lod_state(map) {
            Some(state) => state.hidden(node),
            None => lod::initially_hidden(tree.lod_groups(), node),
        }
    }

    /// The held trees' LOD states for the picture.
    pub(crate) fn lod_presentation(&self) -> BTreeMap<u32, LodMembers> {
        self.map
            .lod_members
            .iter()
            .filter(|(map, _)| self.lod_state(**map).is_some())
            .map(|(map, members)| (*map, members.clone()))
            .collect()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/lod_groups/tests.rs"]
mod tests;
