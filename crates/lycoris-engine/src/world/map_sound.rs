//! A map's member-9 sound bank, attached from the map data independently of
//! scene mode.
use super::{EventAssets, World, audio::MapSoundBank};
use crate::{bgm_control::BgmOrigin, native_sound::NativeBankLoad};
use std::io;

impl World {
    pub(super) fn stop_map_sound_bank(&mut self) -> io::Result<()> {
        let serial = self.audio.map_bank_serial;
        let tick = self.tick();
        if let Some(owner) = self
            .audio
            .native_bgm
            .as_mut()
            .filter(|o| o.has_native_sound())
        {
            owner
                .stop_se_bank(
                    8,
                    0,
                    BgmOrigin {
                        session: 1,
                        tick,
                        order: u32::MAX,
                        serial,
                    },
                )
                .map_err(|error| io::Error::other(error.to_string()))?;
        }
        // Block new playback immediately. Already admitted requests still
        // need the resident source when the audio service drains its queue.
        if let Some(bank) = self.audio.prepared_map_bank.as_mut() {
            bank.sequence_count = Some(0);
        }
        Ok(())
    }

    /// Runs only when a tree is attached/recreated. An absent member 9 leaves
    /// bank 8 alone; a pending bank load refuses replacement.
    pub(super) fn attach_map_sound_bank(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
        new_tree: bool,
    ) -> io::Result<()> {
        if !new_tree
            || !self
                .audio
                .native_bgm
                .as_ref()
                .is_some_and(|owner| owner.has_native_sound())
        {
            return Ok(());
        }
        let member = assets.prepared_map_sound_bank(map)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("map {map} member9 sound bank not prepared"),
            )
        })?;
        if member == MapSoundBank::Absent {
            return Ok(());
        }
        let mut candidate = self.audio.clone();
        if !candidate.queue_map_sound_bank(map, member)? {
            return Ok(());
        }
        candidate
            .native_bgm
            .as_mut()
            .ok_or_else(|| io::Error::other("map bank load: sound manager missing"))?
            .stop_se_bank(
                8,
                0,
                BgmOrigin {
                    session: 1,
                    tick: self.tick(),
                    order: u32::MAX,
                    serial: candidate.map_bank_serial,
                },
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
        self.audio = candidate;
        Ok(())
    }

    /// Stage the pending bank's exact source before Sound. Its load request
    /// still runs after music processing and before the room request.
    pub(crate) fn stage_map_sound_bank_load(&mut self) -> io::Result<()> {
        let Some(source) = self.audio.pending_map_bank else {
            return Ok(());
        };
        self.audio
            .native_bgm
            .as_mut()
            .ok_or_else(|| io::Error::other("map bank load: sound manager missing"))?
            .stage_sound_bank_load(NativeBankLoad {
                request: source.request.serial,
                slot: source.request.slot,
                kind: source.request.kind(),
                alias: source.request.alias,
                content_sha256: source.content_digest,
            })
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(())
    }

    /// Delivery of the source, followed by the sound Sync, publishes the bank
    /// count and releases the pending load. Reset can have already released
    /// an older load.
    pub(crate) fn complete_map_sound_bank_load(&mut self) -> io::Result<()> {
        let Some(load) = self
            .audio
            .native_bgm
            .as_mut()
            .and_then(|owner| owner.take_completed_sound_bank_load())
        else {
            return Ok(());
        };
        if self.audio.complete_map_sound_bank(load) {
            return Ok(());
        }
        if self
            .audio
            .pending_map_bank
            .is_none_or(|source| load.request < source.request.serial)
        {
            return Ok(()); // A sound reset retired that older load.
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "map bank completion does not match the pending D8 source",
        ))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/map_sound_tests.rs"]
mod tests;
