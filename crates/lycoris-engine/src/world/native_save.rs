use super::{AudioRequestKind, World};
use crate::game_state::SeedSource;
use crate::normal_save_native::{self, NativeSaveMetadata, NativeSaveRequest};
use crate::particles::random::FastRandom;
use lycoris_core::Severity;
use std::io;

/// The volume a loaded save's bank-2 track starts at.
pub(crate) const LOADED_SAVE_BGM_VOLUME: i32 = 25_000;

impl World {
    pub fn native_save_bgm_state(&self) -> u16 {
        self.messages
            .windows
            .save_load_snapshot()
            .and_then(|window| window.captured_bgm_bank)
            .or(self.audio.bgm_playing_bank)
            .unwrap_or(-1) as u16
    }

    /// The music a loaded save brings back, before the map's own scripts run.
    /// Bank 2 always gets the saved track, and plays it when bank 2 was the
    /// playing bank; banks 0 and 1 then wait until a script stops bank 2.
    /// Only an ordinary loaded save does this.
    pub(crate) fn install_loaded_save_bgm(&mut self) -> bool {
        let Some(seed) = self.session_seed.as_ref() else {
            return true;
        };
        if seed.provenance.source != SeedSource::NormalSave {
            return true;
        }
        let bank = seed.state.config.saved_bgm_bank();
        let music = u32::from(seed.state.config.saved_bank2_music());
        let plays = bank == 2;
        let mut requests = vec![AudioRequestKind::BgmSet {
            bank: 2,
            music,
            volume: LOADED_SAVE_BGM_VOLUME,
            field_08: 0,
            field_0c: 0,
            flags: 0,
        }];
        if plays {
            requests.push(AudioRequestKind::BgmPlay { bank: 2 });
        }
        let mut accepted = true;
        for request in requests {
            accepted &= self.audio.apply(&request);
            self.push_audio_request(request);
        }
        self.audio.last_request_tick = Some(self.tick);
        self.note(
            Severity::Info,
            "session.entry.loaded_save_bgm",
            format!(
                "loaded save: bank 2 music {music}{}; saved playing bank {}",
                if plays { ", playing" } else { ", stored" },
                bank as i16
            ),
            Some(0x70),
        );
        accepted
    }

    pub fn encode_native_save(&mut self, request: &NativeSaveRequest) -> io::Result<Vec<u8>> {
        if !(1..=99).contains(&request.slot) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native save slot must be one-based in 1..=99",
            ));
        }
        self.cancel_camp_item_use_for_owner_change("native save encoding")?;
        let saved = self.capture_normal_save()?;

        let bank = i32::from(request.bgm_state as i16);
        if !(-1..=2).contains(&bank) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "native save BGM bank is outside the native selector range",
            ));
        }

        let track = self.audio.bgm[2].staged_music.unwrap_or(0) as u16;
        let metadata = NativeSaveMetadata {
            slot: u32::from(request.slot),
            playtime: saved.playtime,
            timestamp: request.timestamp,
            bgm_bank: bank as u16,
            bgm_bank2_track: track,
            // A camp save (mod feature `camp-save`) lists as "Other".
            place: self.camp_save_in_progress().then_some(0),
        };
        let mut seed = self.particles.random().parts().0.seed();
        let bytes = normal_save_native::encode_for_build(
            &saved.state,
            &metadata,
            saved.build,
            &mut seed,
            request.encoding,
        )?;
        let fast = FastRandom::from_seed(seed);
        self.particles.random_mut().set_fast_state(fast);
        self.faces.set_fast_random_state(fast);
        self.messages
            .windows
            .note_save_load_encoded_crc(crate::normal_save::native_header_crc(&bytes)?);
        Ok(bytes)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/native_save/save_window_bgm_tests.rs"]
mod save_window_bgm_tests;

#[cfg(test)]
#[path = "../../tests/unit/world/native_save/loaded_save_bgm_tests.rs"]
mod loaded_save_bgm_tests;
