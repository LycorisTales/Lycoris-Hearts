//! Window 19 (save/load) host boundary. File IO and PAF/fade completion are
//! external facts. Leaving the field sets result 1, starts the fade, waits for
//! it, and publishes the result. Completing a file write never closes it.
use super::super::save_load_window::{self as model, Mode, SaveLoadWindow, SlotKind, State};
use std::io;
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SaveLoadHostRequestKind {
    ReadCatalog,
    Save { slot: u8, overwrite: bool },
    Load { slot: u8 },
    Close { result: i32 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveLoadHostRequest {
    pub sequence: u64,
    pub kind: SaveLoadHostRequestKind,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveLoadRuntime {
    pub model: SaveLoadWindow,
    pub pending: Option<SaveLoadHostRequest>,
    pub animation_settled: bool,
    pub animation_sequence: u64,
    pub result: i32,
    /// Camp Load retains a completed result for 60 frames before committing.
    pub caller_ready: bool,
    pub flags: u8,

    pub captured_bgm_bank: Option<i32>,
    bgm_resumed: bool,
    next_sequence: u64,
    loaded: bool,
    /// The header checksum of the save being written.
    encoded_header_crc: Option<u32>,
    /// The header checksum of a save just written, for the game to keep.
    saved_header_crc: Option<u32>,
}
impl SaveLoadRuntime {
    pub(super) fn new(mode: Mode, generation: u64) -> Self {
        let mut value = Self {
            model: SaveLoadWindow::new(mode, 1).expect("slot1 is valid"),
            pending: None,
            animation_settled: false,
            animation_sequence: (generation << 32) + 1,
            result: 0,
            caller_ready: true,
            flags: 0,
            captured_bgm_bank: None,
            bgm_resumed: false,
            next_sequence: generation << 32,
            loaded: false,
            encoded_header_crc: None,
            saved_header_crc: None,
        };
        value.request(SaveLoadHostRequestKind::ReadCatalog);
        value
    }
    pub(super) fn take_field_bgm_requests(
        &mut self,
        playing: Option<i32>,
    ) -> Vec<crate::world::AudioRequestKind> {
        use crate::world::AudioRequestKind;
        let mut requests = Vec::new();
        if self.captured_bgm_bank.is_none() {
            let bank = playing.unwrap_or(-1);
            self.captured_bgm_bank = Some(bank);
            if bank >= 0 {
                requests.push(AudioRequestKind::BgmPause { bank, fade: 60 });
            }
        }
        // Loaded results 2/3 skip BGM restoration; an ordinary exit
        // uses the exact pre-menu selector, even if another bank became active.
        if self.result != 0 && !self.bgm_resumed {
            self.bgm_resumed = true;
            if !matches!(self.result, 2 | 3)
                && let Some(bank) = self.captured_bgm_bank
                && bank >= 0
            {
                requests.push(AudioRequestKind::BgmPlay { bank });
            }
        }
        requests
    }
    fn invalidate_animation(&mut self) {
        self.animation_settled = false;
        self.animation_sequence += 1;
    }
    pub fn complete_animation(&mut self, sequence: u64, settled: bool) -> io::Result<()> {
        if self.animation_sequence != sequence {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "stale memory-card animation completion",
            ));
        }
        self.animation_settled = settled;
        Ok(())
    }
    fn request(&mut self, kind: SaveLoadHostRequestKind) {
        self.next_sequence += 1;
        self.pending = Some(SaveLoadHostRequest {
            sequence: self.next_sequence,
            kind,
        });
    }
    fn check(&self, sequence: u64) -> io::Result<SaveLoadHostRequestKind> {
        self.pending
            .filter(|r| r.sequence == sequence)
            .map(|r| r.kind)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "stale or absent memory-card request",
                )
            })
    }
    pub(super) fn set_load_parameter(&mut self, load: bool) -> io::Result<()> {
        let mode = if load { Mode::Load } else { Mode::Save };
        if self.model.mode() == mode {
            return Ok(());
        }
        if self.model.state() != &State::Reading {
            return Err(io::Error::other(
                "memory-card mode changed after catalog admission",
            ));
        }
        self.model = SaveLoadWindow::new(mode, 1)?;
        Ok(())
    }
    pub fn accepting_input(&self) -> bool {
        self.animation_settled
            && self.flags & 2 == 0
            && self.pending.is_none()
            && !matches!(
                self.model.state(),
                State::Reading
                    | State::Busy
                    | State::Exit
                    | State::CompletedLoadClosing { .. }
                    | State::ConfirmClosing { .. }
            )
    }
    pub(super) fn run(&mut self, pressed: u16, repeated: u16) {
        // A closing load or confirm completes and advances the child without a
        // new pad edge.
        let closing = matches!(
            self.model.state(),
            State::CompletedLoadClosing { .. } | State::ConfirmClosing { .. }
        );
        if !(self.accepting_input()
            || (closing && self.animation_settled && self.flags & 2 == 0 && self.pending.is_none()))
        {
            return;
        }
        let before = (
            self.model.state().clone(),
            self.model.selected_slot(),
            self.model.first_visible_slot(),
        );
        let request = self
            .model
            .input(model::Input {
                pressed,
                repeated,
                animation_settled: self.animation_settled,
            })
            .expect("input transitions do not perform fallible host operations");
        if (
            self.model.state().clone(),
            self.model.selected_slot(),
            self.model.first_visible_slot(),
        ) != before
        {
            self.invalidate_animation();
        }
        match request {
            Some(model::Request::Save { slot, overwrite }) => {
                self.request(SaveLoadHostRequestKind::Save { slot, overwrite })
            }
            Some(model::Request::Load { slot }) => {
                self.request(SaveLoadHostRequestKind::Load { slot })
            }
            Some(model::Request::Cancel) => {
                self.request(SaveLoadHostRequestKind::Close { result: 1 })
            }
            None if self.model.state() == &State::Reading => {
                self.request(SaveLoadHostRequestKind::ReadCatalog)
            }
            None if self.model.state() == &State::Exit && self.loaded => {
                self.request(SaveLoadHostRequestKind::Close {
                    result: if self.model.load_choice() == model::LoadChoice::StrongFromStart {
                        3
                    } else {
                        2
                    },
                })
            }
            None => {}
        }
    }
    pub fn complete_catalog(
        &mut self,
        sequence: u64,
        result: Result<[SlotKind; model::SLOT_COUNT], String>,
    ) -> io::Result<()> {
        self.complete_catalog_with_completed(sequence, result, [false; model::SLOT_COUNT], None)
    }
    /// `opening` is the slot the cursor starts on; `None` keeps slot 1.
    pub fn complete_catalog_with_completed(
        &mut self,
        sequence: u64,
        result: Result<[SlotKind; model::SLOT_COUNT], String>,
        completed: [bool; model::SLOT_COUNT],
        opening: Option<u8>,
    ) -> io::Result<()> {
        if self.check(sequence)? != SaveLoadHostRequestKind::ReadCatalog {
            return Err(io::Error::other("memory-card reply is not catalog"));
        }
        match result {
            Ok(slots) => {
                self.model.set_catalog(slots)?;
                self.model.set_completed_slots(completed);
                if let Some(slot) = opening {
                    self.model.open_on(slot);
                }
            }
            Err(error) => self.model.reading_failed(error)?,
        }
        self.pending = None;
        self.invalidate_animation();
        Ok(())
    }
    pub fn complete_io(&mut self, sequence: u64, result: Result<(), String>) -> io::Result<()> {
        let kind = self.check(sequence)?;
        if !matches!(
            kind,
            SaveLoadHostRequestKind::Save { .. } | SaveLoadHostRequestKind::Load { .. }
        ) {
            return Err(io::Error::other("memory-card reply is not IO"));
        }
        let loaded = matches!(kind, SaveLoadHostRequestKind::Load { .. }) && result.is_ok();
        let encoded = self.encoded_header_crc.take();
        if matches!(kind, SaveLoadHostRequestKind::Save { .. }) && result.is_ok() {
            self.saved_header_crc = encoded;
        }
        self.model.complete(result)?;
        self.loaded = loaded;
        self.pending = None;
        self.invalidate_animation();
        Ok(())
    }
    /// Note the header checksum of the save about to be written.
    pub(crate) fn note_encoded_header_crc(&mut self, crc: u32) {
        self.encoded_header_crc = Some(crc);
    }
    /// The header checksum of a save written since the last call.
    pub(crate) fn take_saved_header_crc(&mut self) -> Option<u32> {
        self.saved_header_crc.take()
    }
    pub fn complete_close(&mut self, sequence: u64) -> io::Result<()> {
        let SaveLoadHostRequestKind::Close { result } = self.check(sequence)? else {
            return Err(io::Error::other("memory-card reply is not close"));
        };
        self.result = result;
        self.pending = None;
        Ok(())
    }
    /// Replay-visible model and asynchronous host boundary, including future request identity.
    pub fn fold_digest(&self, mut word: impl FnMut(u32)) {
        word(self.model.mode() as u32);
        word(self.stage());
        match self.model.state() {
            State::Confirm { action, yes } | State::ConfirmClosing { action, yes } => {
                word(*action as u32);
                word(u32::from(*yes));
            }
            State::CompletedLoad { choice } | State::CompletedLoadClosing { choice } => {
                word(*choice as u32)
            }
            State::Error(error) => {
                word(error.len() as u32);
                for chunk in error.as_bytes().chunks(4) {
                    let mut bytes = [0; 4];
                    bytes[..chunk.len()].copy_from_slice(chunk);
                    word(u32::from_le_bytes(bytes));
                }
            }
            _ => {}
        }
        word(u32::from(self.model.selected_slot()));
        word(u32::from(self.model.first_visible_slot()));
        word(u32::from(self.model.saved_since_open()));
        word(u32::from(self.model.catalog_available()));
        word(self.model.load_choice() as u32);
        word(self.model.pending_sounds().len() as u32);
        for sound in self.model.pending_sounds() {
            word(sound.id());
        }
        for completed in self.model.completed_slots() {
            word(u32::from(*completed));
        }
        for slot in 1..=99 {
            word(self.model.slot_kind(slot).expect("bounded slot") as u32);
        }
        word(self.animation_sequence as u32);
        word((self.animation_sequence >> 32) as u32);
        word(u32::from(self.animation_settled));
        word(self.result as u32);
        word(u32::from(self.flags));
        word(u32::from(self.caller_ready));
        word(u32::from(self.captured_bgm_bank.is_some()));
        word(self.captured_bgm_bank.unwrap_or(-1) as u32);
        word(u32::from(self.bgm_resumed));
        word(u32::from(self.loaded));
        for crc in [self.encoded_header_crc, self.saved_header_crc] {
            word(u32::from(crc.is_some()));
            word(crc.unwrap_or(0));
        }
        word(self.next_sequence as u32);
        word((self.next_sequence >> 32) as u32);
        word(u32::from(self.pending.is_some()));
        if let Some(request) = self.pending {
            word(request.sequence as u32);
            word((request.sequence >> 32) as u32);
            match request.kind {
                SaveLoadHostRequestKind::ReadCatalog => word(0),
                SaveLoadHostRequestKind::Save { slot, overwrite } => {
                    word(1);
                    word(u32::from(slot));
                    word(u32::from(overwrite));
                }
                SaveLoadHostRequestKind::Load { slot } => {
                    word(2);
                    word(u32::from(slot));
                }
                SaveLoadHostRequestKind::Close { result } => {
                    word(3);
                    word(result as u32);
                }
            }
        }
    }
    pub fn retained_bytes(&self) -> usize {
        self.model.retained_sound_bytes()
            + match self.model.state() {
                State::Error(message) => message.capacity(),
                _ => 0,
            }
    }
    pub(super) fn stage(&self) -> u32 {
        match self.model.state() {
            State::Reading => 0,
            State::Select => 1,
            State::Confirm { .. } => 2,
            State::Busy => 3,
            State::Success => 4,
            State::Error(_) => 5,
            State::Exit => 6,
            State::CompletedLoad { .. } => 7,
            State::CompletedLoadClosing { .. } => 8,
            State::ConfirmClosing { .. } => 9,
        }
    }
}
#[cfg(test)]
#[path = "../../tests/unit/message/save_load_runtime/tests.rs"]
mod tests;
