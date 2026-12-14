//! Object registration appends each registered object to the task list before
//! its sentinel. Handler object groups are developed without interleaving
//! another handler's nodes; their stored serial plus the authored node
//! ordinal preserves this registration order. A new background tree also
//! re-appends non-shadow character objects in physical slot order.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ActorRegistration {
    actor: ActorId,
    // Sorting the render objects does not recreate simulation tasks.
    #[serde(default)]
    task_serial: u64,
    serial: u64,
    shadow_sorted: bool,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ObjectRegistration {
    next: u64,
    #[serde(skip)]
    dispatch_end: Option<u64>,
    #[serde_as(as = "[_; crate::actors::ACTOR_SLOTS]")]
    actors: [Option<ActorRegistration>; crate::actors::ACTOR_SLOTS],
    maps: BTreeMap<u64, u64>,
    map_renderer_constructor_flags: BTreeMap<u64, u8>,
}
impl Default for ObjectRegistration {
    fn default() -> Self {
        Self {
            next: 1,
            dispatch_end: None,
            actors: [None; crate::actors::ACTOR_SLOTS],
            maps: BTreeMap::new(),
            map_renderer_constructor_flags: BTreeMap::new(),
        }
    }
}
impl ObjectRegistration {
    /// The renderer nodes are destroyed by the parameter reset. Registration keys
    /// keep increasing across the whole MainLoop/presentation timeline.
    pub(super) fn clear_for_native_reset(&mut self) {
        self.actors.fill(None);
        self.maps.clear();
        self.map_renderer_constructor_flags.clear();
    }
    pub(super) fn begin_dispatch(&mut self) {
        self.dispatch_end = Some(self.next);
    }

    pub(super) fn admitted(&self, serial: u64) -> bool {
        self.dispatch_end.is_none_or(|end| serial < end)
    }

    pub(super) fn allocate(&mut self) -> io::Result<u64> {
        let serial = self.next;
        self.next = serial
            .checked_add(1)
            .ok_or_else(|| io::Error::other("object registration serial exhausted"))?;
        Ok(serial)
    }
    pub(super) fn register_actor(&mut self, actor: ActorId) -> io::Result<u64> {
        if usize::from(actor.index) >= self.actors.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "object registration actor slot exceeds its source bound",
            ));
        }
        let serial = self.allocate()?;
        self.actors[usize::from(actor.index)] = Some(ActorRegistration {
            actor,
            task_serial: serial,
            serial,
            shadow_sorted: false,
        });
        Ok(serial)
    }
    pub(super) fn retire_actor(&mut self, actor: ActorId) {
        if let Some(slot) = self.actors.get_mut(usize::from(actor.index))
            && slot.is_some_and(|entry| entry.actor == actor)
        {
            *slot = None;
        }
    }
    /// Re-sorting draw objects does not re-register the joints that
    /// consume the wind stream. Unregistered ties retain slot order.
    pub(super) fn order_receivers(&self, ids: &mut [ActorId]) {
        ids.sort_by_key(|&id| self.actor_task(id));
    }

    pub(super) fn actor_task(&self, actor: ActorId) -> u64 {
        self.actors
            .get(usize::from(actor.index))
            .and_then(|entry| *entry)
            .filter(|entry| entry.actor == actor)
            .map_or(0, |entry| {
                if entry.task_serial == 0 {
                    entry.serial
                } else {
                    entry.task_serial
                }
            })
    }

    pub fn actor(&self, actor: ActorId) -> u64 {
        self.actors
            .get(usize::from(actor.index))
            .and_then(|entry| *entry)
            .filter(|entry| entry.actor == actor)
            .map_or(0, |entry| entry.serial)
    }
    pub fn actor_shadow_sorted(&self, actor: ActorId) -> bool {
        self.actors
            .get(usize::from(actor.index))
            .and_then(|entry| *entry)
            .is_some_and(|entry| entry.actor == actor && entry.shadow_sorted)
    }
    #[cfg(test)]
    pub(super) fn register_map(&mut self, resource: MapResource) -> io::Result<u64> {
        self.register_map_tree(resource, false)
    }
    pub(super) fn register_map_tree(
        &mut self,
        resource: MapResource,
        new_tree: bool,
    ) -> io::Result<u64> {
        if !new_tree && let Some(serial) = self.maps.get(&resource.serial) {
            return Ok(*serial);
        }
        if !self.maps.contains_key(&resource.serial) && self.maps.len() >= 4 {
            return Err(io::Error::other(
                "object registration map owners exceed four native slots",
            ));
        }
        let serial = self.allocate()?;
        self.maps.insert(resource.serial, serial);
        if new_tree {
            // The re-append walks the contiguous character slots, not the
            // creation list. Normal polygon type 0x100 and character
            // frame-filter classes are added here; projected 0x110/0x111 and
            // volume 0x120/0x121 have separate insertion rules, so this key
            // addresses ordinary/filter submissions.
            for index in 0..self.actors.len() {
                if let Some(entry) = self.actors[index] {
                    let serial = self.allocate()?;
                    self.actors[index] = Some(ActorRegistration {
                        serial,
                        shadow_sorted: true,
                        ..entry
                    });
                }
            }
        }
        Ok(serial)
    }
    pub fn map(&self, resource: MapResource) -> u64 {
        self.maps.get(&resource.serial).copied().unwrap_or(0)
    }
    /// The kept map resource may outlive its object tree. Only tree
    /// creation takes fresh constructor bits; ordinary reuse keeps them.
    pub(super) fn capture_map_renderer_constructor_flags(
        &mut self,
        resource: MapResource,
        new_tree: bool,
        flags: u8,
    ) -> io::Result<()> {
        if !self.maps.contains_key(&resource.serial) {
            return Err(io::Error::other(
                "map renderer birth has no registered tree",
            ));
        }
        if new_tree {
            self.map_renderer_constructor_flags
                .insert(resource.serial, flags);
        }
        Ok(())
    }
    pub fn map_renderer_constructor_flags(&self, resource: MapResource) -> Option<u8> {
        self.map_renderer_constructor_flags
            .get(&resource.serial)
            .copied()
    }
    pub(super) fn retain_maps(&mut self, resources: &[MapResource]) {
        self.maps
            .retain(|request, _| resources.iter().any(|resource| resource.serial == *request));
        self.map_renderer_constructor_flags
            .retain(|request, _| resources.iter().any(|resource| resource.serial == *request));
    }
    pub fn retained_bytes(&self) -> usize {
        if self.maps.is_empty() {
            0
        } else {
            self.maps.len() * (std::mem::size_of::<(u64, u64)>() + 32)
                + 256
                + if self.map_renderer_constructor_flags.is_empty() {
                    0
                } else {
                    self.map_renderer_constructor_flags.len()
                        * (std::mem::size_of::<(u64, u8)>() + 32)
                        + 256
                }
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.next as u32);
        fold((self.next >> 32) as u32);
        for entry in &self.actors {
            fold(u32::from(entry.is_some()));
            if let Some(entry) = entry {
                fold(u32::from(entry.actor.index));
                fold(entry.actor.generation);
                fold(entry.serial as u32);
                fold((entry.serial >> 32) as u32);
                fold(u32::from(entry.shadow_sorted));
            }
        }
        fold(self.maps.len() as u32);
        for (request, serial) in &self.maps {
            fold(*request as u32);
            fold((*request >> 32) as u32);
            fold(*serial as u32);
            fold((*serial >> 32) as u32);
        }
        if !self.map_renderer_constructor_flags.is_empty() {
            fold(0x5950_059d);
            fold(self.map_renderer_constructor_flags.len() as u32);
            for (resource, flags) in &self.map_renderer_constructor_flags {
                fold(*resource as u32);
                fold((*resource >> 32) as u32);
                fold(u32::from(*flags));
            }
        }
    }
}

impl World {
    pub(super) fn reconcile_object_registration_maps(&mut self) {
        let resources = self
            .map
            .slots
            .slots()
            .iter()
            .filter_map(|slot| slot.resource)
            .collect::<Vec<_>>();
        self.object_registration.retain_maps(&resources);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/object_registration.rs"]
mod tests;
