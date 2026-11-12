use super::World;
use crate::normal_save_native::{self, NativeSaveMetadata, NativeSaveRequest};
use crate::particles::random::FastRandom;
use std::io;

impl World {
    pub fn native_save_bgm_state(&self) -> u16 {
        self.messages
            .windows
            .save_load_snapshot()
            .and_then(|window| window.captured_bgm_bank)
            .or(self.audio.bgm_playing_bank)
            .unwrap_or(-1) as u16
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
        Ok(bytes)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/native_save/save_window_bgm_tests.rs"]
mod save_window_bgm_tests;
