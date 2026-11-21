//! The session's [`GroundQuery`]: the two landscape primitives the floor
//! follow needs, taken from the displayed map through [`EventAssets`].
//!
//! The session supplies height and line-crossing queries through its asset
//! provider. This adapter reports an unanswered lookup as "no landscape".
use super::{
    EventAssets,
    fall_ground::{
        BackgroundPayload, BackgroundQueryState, BackgroundWrite, GroundAdmission, GroundBinding,
        GroundSourceIdentity,
    },
};
use crate::movement::battle_floor::{BattleGroundQuery, BattleHeight};
use crate::movement::{CrossSegment, GroundHit, GroundQuery};
use std::io;

/// A [`GroundQuery`] over one displayed map.
pub struct AssetGround<'a> {
    assets: &'a mut dyn EventAssets,
    map: Option<u32>,
    landscape: bool,
    background_query: Option<BackgroundQueryState>,
    qualified_absence: bool,
    absence_source: Option<GroundSourceIdentity>,
    /// The provider's refusal to qualify slot0's ground, kept for the caller.
    admission_fault: Option<String>,
    #[cfg(feature = "step2-debug")]
    debug_walk_freely: bool,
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
            background_query: None,
            qualified_absence: false,
            absence_source: None,
            admission_fault: None,
            #[cfg(feature = "step2-debug")]
            debug_walk_freely: false,
            height_misses: 0,
            cross_misses: 0,
            height_hits: 0,
        }
    }

    pub fn with_background_query(
        assets: &'a mut dyn EventAssets,
        map: Option<u32>,
        binding: GroundBinding,
        state: BackgroundQueryState,
    ) -> Self {
        // Height lookups read slot 0's RLF data as it lies, with no admission
        // step that can fail. A provider that cannot qualify the slot
        // (unprepared metadata, a digest mismatch, an archive read error) keeps
        // the provider's plain landscape answer, and the reason is kept for the
        // caller to state instead of being dropped.
        let mut admission_fault = None;
        let admission = if !binding.enabled() {
            Some(GroundAdmission::Disabled)
        } else if binding.resource.map(|resource| resource.map) == map {
            match assets.prepared_ground_admission(binding) {
                Ok(admission) => Some(admission),
                Err(error) => {
                    admission_fault = Some(format!("ground admission: {error}"));
                    None
                }
            }
        } else {
            None
        };
        let absence_source = if admission == Some(GroundAdmission::Absent) {
            match assets.prepared_ground_identity(binding) {
                Ok(identity) => identity,
                Err(error) => {
                    admission_fault = Some(format!("ground source identity: {error}"));
                    None
                }
            }
        } else {
            None
        };
        let mut query = Self::new(assets, map);
        if let Some(admission) = admission {
            query.landscape = matches!(admission, GroundAdmission::Enabled { .. });
            query.qualified_absence = !query.landscape;
        }
        query.background_query = Some(state);
        query.absence_source = absence_source;
        query.admission_fault = admission_fault;
        query
    }

    /// Why the provider could not qualify slot0's ground for this query, if
    /// it could not. The query then answers from the provider's landscape
    /// alone ([`Self::landscape`]); the caller states the reason.
    #[must_use]
    pub fn admission_fault(&self) -> Option<&str> {
        self.admission_fault.as_deref()
    }

    pub fn background_query(&self) -> Option<&BackgroundQueryState> {
        self.background_query.as_ref()
    }

    /// The provider the query reads, for writes made between casts.
    pub(crate) fn assets_mut(&mut self) -> &mut dyn EventAssets {
        &mut *self.assets
    }

    /// The cross-vector query clears the destination rejection marker and
    /// payload bit 7 before accepting its queried height.
    #[cfg(feature = "step2-debug")]
    pub(crate) fn set_debug_walk_freely(&mut self, enabled: bool) {
        self.debug_walk_freely = enabled;
    }

    #[must_use]
    pub fn landscape(&self) -> bool {
        self.landscape
    }
}

impl GroundQuery for AssetGround<'_> {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit> {
        let full = self.assets.native_ground_height(self.map, point)?;
        let answer = if let Some(full) = full {
            if let Some(state) = &mut self.background_query {
                state.apply(full.cache_write, full.source);
            }
            match full.cache_write {
                BackgroundWrite::Replace(payload) => Some(GroundHit {
                    height: full.height,
                    accepted: payload.accepted(),
                    payload: payload.words_1430_145f[0],
                    group: payload.selector(),
                    land_event: payload.words_1430_145f[1],
                    camera_payload: payload.words_1430_145f[2],
                }),
                BackgroundWrite::Preserve => None,
            }
        } else {
            self.assets.ground_height(self.map, point)?
        };
        let hit = match answer {
            Some(hit) => {
                self.height_hits = self.height_hits.saturating_add(1);
                hit
            }
            None => {
                self.height_misses = self.height_misses.saturating_add(1);
                GroundHit {
                    height: point[1],
                    accepted: false,
                    payload: 0,
                    group: 0,
                    land_event: 0,
                    camera_payload: 0,
                }
            }
        };
        #[cfg(feature = "step2-debug")]
        let hit = if self.debug_walk_freely {
            // The shared cache is written after the height lookup.
            // A partial legacy GroundHit cannot initialize the other words.
            if let Some(payload) = self
                .background_query
                .as_mut()
                .and_then(|state| state.payload.as_mut())
            {
                payload.rejected_14e0 = 0;
                payload.words_1430_145f[0] &= !0x80;
            }
            GroundHit {
                accepted: true,
                payload: hit.payload & !0x80,
                ..hit
            }
        } else {
            hit
        };
        Ok(hit)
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

    fn absent_cross(&mut self) -> io::Result<()> {
        if self.qualified_absence
            && let Some(state) = &mut self.background_query
        {
            state.apply(
                BackgroundWrite::Replace(BackgroundPayload::reset(false)),
                self.absence_source,
            );
        }
        Ok(())
    }
}

impl BattleGroundQuery for AssetGround<'_> {
    fn battle_height(&mut self, point: [f32; 3]) -> io::Result<BattleHeight> {
        // The height lookup returns the input Y before clearing the background's
        // query cache when slot 0 is disabled or its RLF pointer is null. The
        // landscape info still reads the preserved rejection/payload.
        if self.qualified_absence {
            let payload = self
                .background_query
                .as_ref()
                .and_then(|state| state.payload)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Battle2 disabled/null GetHeight reads uninitialized native query cache",
                    )
                })?;
            return Ok(if payload.accepted() {
                BattleHeight {
                    height: point[1],
                    accepted: true,
                    payload: payload.words_1430_145f,
                }
            } else {
                BattleHeight::MISS
            });
        }
        if let Some(full) = self.assets.native_ground_height(self.map, point)? {
            if let Some(state) = &mut self.background_query {
                state.apply(full.cache_write, full.source);
            }
            let hit = match full.cache_write {
                BackgroundWrite::Replace(payload) if payload.accepted() => BattleHeight {
                    height: full.height,
                    accepted: true,
                    payload: payload.words_1430_145f,
                },
                BackgroundWrite::Replace(_) => BattleHeight::MISS,
                BackgroundWrite::Preserve => {
                    let payload = self.background_query.as_ref().and_then(|state| state.payload)
                        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported,
                            "Battle2 preserved GetHeight reads uninitialized native query cache"))?;
                    if payload.accepted() {
                        BattleHeight {
                            height: full.height,
                            accepted: true,
                            payload: payload.words_1430_145f,
                        }
                    } else {
                        BattleHeight::MISS
                    }
                }
            };
            if hit.accepted {
                self.height_hits = self.height_hits.saturating_add(1);
            } else {
                self.height_misses = self.height_misses.saturating_add(1);
            }
            return Ok(hit);
        }
        if !self.landscape {
            self.absent_cross()?;
            self.height_misses = self.height_misses.saturating_add(1);
            return Ok(BattleHeight::MISS);
        }
        // The battle height step copies all 48 bytes into two persistent recovery
        // snapshots. A legacy three-word GroundHit cannot qualify the other nine words.
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Battle2 terrain requires a prepared native twelve-word height result",
        ))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/ground/battle_floor.rs"]
mod battle_floor_tests;
