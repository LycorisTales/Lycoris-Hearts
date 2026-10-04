//! AttachData_Main's source-owned member9 bank, independent of scene mode.
use super::{EventAssets, World, audio::MapSoundBank};
use crate::{bgm_control::BgmOrigin, native_sound::NativeBankLoad};
use std::io;

impl World {
    /// USA275E28..54 and27602C..5C run only when a tree is attached/recreated.
    /// Absent member9 leaves bank8 alone; a nonzero D8 refuses replacement.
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
                format!("map {map} member9 has no prepared native sound answer"),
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
            .ok_or_else(|| io::Error::other("map bank load lost its native sound manager"))?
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

    /// Stage D8's exact source before Sound. Its task4 admission still runs
    /// after music processing and before the room request in CRadiSound::Run.
    pub(crate) fn stage_map_sound_bank_load(&mut self) -> io::Result<()> {
        let Some(source) = self.audio.pending_map_bank else {
            return Ok(());
        };
        self.audio
            .native_bgm
            .as_mut()
            .ok_or_else(|| io::Error::other("map bank load lost its native sound manager"))?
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

    /// The source receipt, followed by native Sync, publishes count+98 and
    /// releases DC/D8. Reset can have already released an older DC owner.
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
            return Ok(()); // Native Reset retired that older RadiSound DC.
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
