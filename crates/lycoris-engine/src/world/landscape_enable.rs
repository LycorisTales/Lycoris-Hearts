//! The selectable landscape groups: a landscape-following character's
//! collision attribute bits 12..15 open the kind-0 groups 0x5A..0x5D before
//! its ground casts, and the end of the character walk closes all four.
use super::{EventAssets, MapResource, World};
use crate::background;
use std::{io, sync::Arc};

/// The selectable groups, 0x5A upwards.
const GROUPS: u8 = 4;

/// The selectable groups of one walk and the objects they attached.
pub(super) struct EnableGroups {
    map: u32,
    present: u8,
    tree: Option<(u32, Arc<background::VisibilityTree>)>,
    nodes: [Option<u32>; GROUPS as usize],
    /// The tree's inputs, read at the first write that needs them.
    inputs: Option<background::VisibilityInputs>,
    /// The display rates the provider's refresh reads, taken once.
    rates: Option<Vec<Option<f32>>>,
}

/// Slot 0's landscape as the selection finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Owner {
    map: Option<u32>,
    resource: Option<MapResource>,
}

/// One character walk's selection state.
#[derive(Default)]
pub(super) struct WalkEnable {
    /// The landscape the groups were found on; None before the first lookup.
    owner: Option<Owner>,
    groups: Option<EnableGroups>,
    /// The walk's first setting selected and refreshed the provider's
    /// landscape, so its live query states take the writes.
    bound: bool,
}

impl World {
    /// No landscape while slot 0's status is 0x2000.
    fn landscape_enable_owner(&self) -> Owner {
        let null = self.map.slots.slots()[0].status == 0x2000;
        Owner {
            map: self.map.data_map().filter(|_| !null),
            resource: self.map.data_resource().filter(|_| !null),
        }
    }

    /// The selectable groups slot 0's landscape holds, and the objects they
    /// attached; None when it holds none.
    pub(super) fn landscape_enable_groups(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<Option<EnableGroups>> {
        let Some(map) = self.landscape_enable_owner().map else {
            return Ok(None);
        };
        let Some(present) = assets.landscape_enable_groups(map)? else {
            self.note_once(
                "session.landscape.enable_unprepared",
                format!(
                    "map {map} has no prepared answer for its selectable landscape groups 0x5A..0x5D: collision attributes open none of them"
                ),
                None,
            );
            return Ok(None);
        };
        let present = present & ((1 << GROUPS) - 1);
        if present == 0 {
            return Ok(None);
        }
        let tree = self.slot0_tree(assets)?;
        let mut nodes = [None; GROUPS as usize];
        if let Some((_, tree)) = &tree {
            for (index, node) in (0..GROUPS).zip(nodes.iter_mut()) {
                if present & (1 << index) != 0 {
                    *node = tree.attached_node(0, 0x5a + index);
                }
            }
        }
        Ok(Some(EnableGroups {
            map,
            present,
            tree,
            nodes,
            inputs: None,
            rates: None,
        }))
    }

    /// Finds the walk's groups at its first setting; `bound` says that
    /// setting selected and refreshed the provider's landscape.
    pub(super) fn resolve_landscape_enable(
        &mut self,
        assets: &mut dyn EventAssets,
        walk: &mut WalkEnable,
        bound: bool,
    ) -> io::Result<()> {
        walk.owner = Some(self.landscape_enable_owner());
        walk.groups = self.landscape_enable_groups(assets)?;
        walk.bound = bound;
        Ok(())
    }

    /// One selection in the walk. Nothing closes the groups between casts:
    /// every later reader in the walk sees the last selection. Returns
    /// whether the provider's live query states changed.
    pub(super) fn select_landscape_enable(
        &mut self,
        assets: &mut dyn EventAssets,
        walk: &mut WalkEnable,
        mask: u32,
    ) -> io::Result<bool> {
        let owner = self.landscape_enable_owner();
        if walk.owner != Some(owner) {
            // No first setting found them, or slot 0's landscape changed
            // since: the provider was not refreshed for this landscape in
            // this walk.
            walk.owner = Some(owner);
            walk.groups = self.landscape_enable_groups(assets)?;
            walk.bound = false;
        }
        let Some(groups) = walk.groups.as_mut() else {
            return Ok(false);
        };
        self.landscape_enable(assets, groups, mask, walk.bound)
    }

    /// Closes every selectable group once the character walk is over, also
    /// when no character ran. Without the walk's own state the provider is
    /// bound under the first setting's own rule.
    pub(super) fn close_landscape_enable(
        &mut self,
        assets: &mut dyn EventAssets,
        walk: Option<&mut WalkEnable>,
    ) -> io::Result<()> {
        match walk {
            Some(walk) => {
                self.select_landscape_enable(assets, walk, 0)?;
            }
            None => {
                let battle = self
                    .session_seed
                    .as_ref()
                    .is_some_and(|seed| seed.state.flags.get(220));
                let bound = (self.field_active || battle) && self.map.data_resource().is_some();
                let mut walk = WalkEnable::default();
                self.resolve_landscape_enable(assets, &mut walk, bound)?;
                self.select_landscape_enable(assets, &mut walk, 0)?;
            }
        }
        Ok(())
    }

    /// Each present group takes its write: a set mask bit opens it and a
    /// clear bit closes it, and the object it attached takes the same write
    /// as Command 0x48 gives it. A bound walk's provider then takes the
    /// writes into its live query states. Returns whether those changed.
    pub(super) fn landscape_enable(
        &mut self,
        assets: &mut dyn EventAssets,
        groups: &mut EnableGroups,
        mask: u32,
        bound: bool,
    ) -> io::Result<bool> {
        let empty = background::VisibilityInputs::default();
        for index in 0..GROUPS {
            if groups.present & (1 << index) == 0 {
                continue;
            }
            let request = background::landscape_enable_request(index, mask);
            self.map
                .landscape_visibility
                .push(request, self.limits.background_visibility)?;
            let Some(node) = groups.nodes[usize::from(index)] else {
                continue;
            };
            let Some((map, tree)) = &groups.tree else {
                continue;
            };
            let map = *map;
            // Only a gated object or one with a display rate reads the inputs.
            let needs = tree.needs_inputs(node) || self.object_rate(map, node).is_some();
            if needs && groups.inputs.is_none() {
                groups.inputs = Some(self.visibility_inputs(assets, map)?);
            }
            let inputs = match &groups.inputs {
                Some(inputs) if needs => inputs,
                _ => &empty,
            };
            tree.write_attached(
                node,
                request.hidden,
                inputs,
                map,
                &mut self.map.object_visibility,
            )?;
        }
        if !bound {
            return Ok(false);
        }
        let Some(resource) = self
            .map
            .data_resource()
            .filter(|resource| resource.map == groups.map)
        else {
            return Ok(false);
        };
        if groups.rates.is_none() {
            groups.rates = Some(self.object_visibility_rates(groups.map));
        }
        let day = self.map.background_phase()?;
        let view = background::ObjectVisibilityView {
            requests: &self.map.visibility,
            landscape: &self.map.landscape_visibility,
            objects: &self.map.object_visibility,
            rates: groups.rates.as_deref().unwrap_or(&[]),
        };
        let applied = assets.apply_landscape_enable(
            resource,
            self.map.animation.evaluated_frame(),
            day,
            &self.map.object_animation.frames,
            view,
        )?;
        let changed = applied == Some(true);
        if changed {
            self.capture_field_landscape(assets)?;
        }
        Ok(changed)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/landscape_enable/tests.rs"]
mod tests;
