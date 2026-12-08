use super::{EventAssets, MapResource, World};
use lycoris_formats::ssf::TransformChannels;
use std::{collections::BTreeMap, io};

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Group {
    pub flags: u16,
    pub origin: [f32; 3],
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct HeightGrid {
    pub node: usize,
    pub world: [[f32; 4]; 4],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Runtime {
    pub resource: MapResource,
    /// Prepared content for the current terrain instance. Where earlier
    /// background queries came from is kept in the separate World cache.
    pub ground_source: Option<super::fall_ground::GroundSourceIdentity>,
    pub groups: Vec<Group>,
    pub binding: bool,
    pub grids: Vec<HeightGrid>,
    pub locals: Vec<TransformChannels>,
    pub euler: [f32; 3],
}

impl Runtime {
    pub fn new(resource: MapResource) -> Self {
        Self {
            resource,
            ground_source: None,
            groups: Vec::new(),
            binding: false,
            grids: Vec::new(),
            locals: Vec::new(),
            euler: [0.0; 3],
        }
    }

    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.groups.capacity() * std::mem::size_of::<Group>()
            + self.grids.capacity() * std::mem::size_of::<HeightGrid>()
            + self.locals.capacity() * std::mem::size_of::<TransformChannels>()
    }

    pub fn validate_bounds(&self) -> io::Result<()> {
        if self.groups.len() > 255 || self.grids.len() > 65_536 || self.locals.len() > 65_536 {
            return Err(io::Error::other(
                "field terrain runtime exceeds source bounds",
            ));
        }
        Ok(())
    }

    pub(crate) fn fold(&self, word: &mut impl FnMut(u32)) {
        word(self.resource.map);
        word(self.resource.serial as u32);
        word((self.resource.serial >> 32) as u32);
        word(self.groups.len() as u32);
        for group in &self.groups {
            word(group.flags.into());
            for lane in group.origin {
                word(lane.to_bits());
            }
        }
        word(self.binding.into());
        word(self.grids.len() as u32);
        for grid in &self.grids {
            word(grid.node as u32);
            for lane in grid.world.into_iter().flatten() {
                word(lane.to_bits());
            }
        }
        word(self.locals.len() as u32);
        for local in &self.locals {
            for lane in local
                .rotation
                .into_iter()
                .chain(local.position)
                .chain(local.scale)
            {
                word(lane.to_bits());
            }
        }
        for lane in self.euler {
            word(lane.to_bits());
        }
        if let Some(source) = self.ground_source {
            // Terrain without a ground source (test fixtures) hashes none of this.
            word(0x3144_474e); // NGD1
            source.fold(word);
        }
    }
}

pub(crate) fn digest(runtimes: &BTreeMap<u64, Runtime>) -> Option<[u8; 32]> {
    if runtimes.is_empty() {
        return None;
    }
    let mut hash = lycoris_core::digest::Digest::new();
    let mut word = |value: u32| hash.update(&value.to_le_bytes());
    word(runtimes.len() as u32);
    for runtime in runtimes.values() {
        runtime.fold(&mut word);
    }
    Some(hash.finish())
}

impl World {
    pub(crate) fn bind_field_landscape_resource(
        &self,
        assets: &mut dyn EventAssets,
        resource: MapResource,
    ) -> io::Result<()> {
        assets.select_field_landscape(resource, self.map.landscape_runtimes.get(&resource.serial))
    }

    pub(crate) fn bind_field_landscape(&self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if let Some(resource) = self.map.data_resource() {
            self.bind_field_landscape_resource(assets, resource)?;
        }
        Ok(())
    }

    pub(crate) fn capture_field_landscape(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if let Some(resource) = self.map.data_resource() {
            let runtime = self
                .map
                .landscape_runtimes
                .entry(resource.serial)
                .or_insert_with(|| Runtime::new(resource));
            if !assets.capture_field_landscape(runtime)? {
                self.map.landscape_runtimes.remove(&resource.serial);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_landscape/tests.rs"]
mod tests;
