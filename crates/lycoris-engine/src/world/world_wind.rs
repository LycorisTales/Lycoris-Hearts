use super::{EventAssets, World};
use crate::particles::random::ParticleRandom;
use std::{io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldWind {
    pub node: usize,
    pub magnitude: f32,
    pub randomness: f32,
    /// Run0x001CBDAC rotates cpcV1=(0,-1,0) without translation.
    pub direction: [f32; 3],

    pub exclusion_mask: u32,
}
impl WorldWind {
    pub fn force(&self, receiver: u32, random: &mut ParticleRandom<impl Sized>) -> [f32; 3] {
        if self.exclusion_mask & receiver != 0 {
            return [0.; 3];
        }
        let scale = self.magnitude + self.randomness * random.unit();
        self.direction.map(|axis| axis * scale)
    }
}

#[serde_with::serde_as]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MapWindPack {
    pub map: u32,
    pub winds: Vec<WorldWind>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub animation: Option<Arc<super::map_particles::PreparedAnimation>>,
}
impl MapWindPack {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.winds.capacity() * std::mem::size_of::<WorldWind>()
            + self.animation.as_ref().map_or(0, |animation| {
                animation.retained_bytes() + 2 * std::mem::size_of::<usize>()
            })
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MapWindOwner {
    pub observed_map: Option<u32>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub pack: Option<Arc<MapWindPack>>,
    pub winds: Vec<WorldWind>,
    pub locals: Vec<lycoris_formats::ssf::TransformChannels>,
    pub euler: [f32; 3],
}
impl MapWindOwner {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.pack.as_ref().map_or(0, |pack| pack.retained_bytes())
            + self.winds.capacity() * std::mem::size_of::<WorldWind>()
            + self.locals.capacity()
                * std::mem::size_of::<lycoris_formats::ssf::TransformChannels>()
    }
}

impl World {
    pub(super) fn world_wind_stage(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if self.map.displayed != self.map_wind.observed_map {
            let pack = self
                .map
                .displayed
                .map(|map| assets.map_wind_pack(map))
                .transpose()?
                .flatten();
            self.map_wind = MapWindOwner {
                observed_map: self.map.displayed,
                winds: pack
                    .as_ref()
                    .map_or_else(Vec::new, |pack| pack.winds.clone()),
                pack,
                locals: Vec::new(),
                euler: [0.; 3],
            };
        }
        if let Some(pack) = self.map_wind.pack.as_ref() {
            assets.sample_map_wind_with_root(
                pack,
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &mut self.map_wind.locals,
                &mut self.map_wind.euler,
                &mut self.map_wind.winds,
                self.map.root_position_before_animation(),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/world_wind/tests.rs"]
mod tests;
