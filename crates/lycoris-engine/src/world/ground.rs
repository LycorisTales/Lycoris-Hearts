//! The session's [`GroundQuery`]: the two landscape primitives the floor
//! follow needs, taken from the displayed map through [`EventAssets`].
//!
//! The session supplies height and line-crossing queries through its asset
//! provider. This adapter reports an unanswered lookup as "no landscape".
use super::EventAssets;
use crate::movement::{CrossSegment, GroundHit, GroundQuery};
use std::io;

/// A [`GroundQuery`] over one displayed map.
pub struct AssetGround<'a> {
    assets: &'a mut dyn EventAssets,
    map: Option<u32>,
    landscape: bool,
    /// Lookups the provider did not answer.
    pub height_misses: u32,
    pub cross_misses: u32,
    pub height_hits: u32,
}

impl<'a> AssetGround<'a> {
    pub fn new(assets: &'a mut dyn EventAssets, map: Option<u32>) -> Self {
        let landscape = map.is_some_and(|map| assets.has_landscape(map));
        Self {
            assets,
            map,
            landscape,
            height_misses: 0,
            cross_misses: 0,
            height_hits: 0,
        }
    }

    #[must_use]
    pub fn landscape(&self) -> bool {
        self.landscape
    }
}

impl GroundQuery for AssetGround<'_> {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit> {
        match self.assets.ground_height(self.map, point)? {
            Some(hit) => {
                self.height_hits = self.height_hits.saturating_add(1);
                Ok(hit)
            }
            None => {
                self.height_misses = self.height_misses.saturating_add(1);

                Ok(GroundHit {
                    height: point[1],
                    accepted: false,
                    payload: 0,
                    group: 0,

                    land_event: 0,
                    camera_payload: 0,
                })
            }
        }
    }

    fn cross_line(
        &mut self,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        let answer = self.assets.ground_cross_line(self.map, group, from, to)?;
        if answer.is_none() {
            self.cross_misses = self.cross_misses.saturating_add(1);
        }
        Ok(answer)
    }

    fn has_landscape(&self) -> bool {
        self.landscape
    }
}
