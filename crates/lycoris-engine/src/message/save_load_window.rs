//! The field memory-card save/load window, with an explicit 99-slot policy.
//! PAF completion and pad repeat belong to the caller. This model never performs
//! storage or reports successful IO before the host supplies its result.
use std::io;
pub const SLOT_COUNT: usize = 99;
pub const VISIBLE_ROWS: usize = 4;
pub const PAD_CONFIRM: u16 = 0x4000;
pub const PAD_CANCEL: u16 = 0x2000;
pub const PAD_UP: u16 = 0x10;
pub const PAD_DOWN: u16 = 0x40;
pub const PAD_PAGE_PREV: u16 = 0x100;
pub const PAD_PAGE_NEXT: u16 = 0x200;
/// Boundary page cursor moves pass 6.0 frames to the cursor.
pub const PAGE_CURSOR_FRAMES: u32 = 6;

pub const PORTRAIT_REFRESH_TICKS: u32 = 2;
pub const REPEAT_DELAY: u32 = 12;
pub const REPEAT_INTERVAL: u32 = 3;
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    Save,
    Load,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotKind {
    Empty,
    Ready,
    Damaged,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Confirmation {
    NewSave,
    Overwrite,
    Load,
    ExitUnsaved,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadChoice {
    Continue,
    StrongFromStart,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum State {
    Reading,
    Select,
    Confirm { action: Confirmation, yes: bool },
    ConfirmClosing { action: Confirmation, yes: bool },
    CompletedLoad { choice: LoadChoice },
    CompletedLoadClosing { choice: LoadChoice },
    Busy,
    Success,
    Error(String),
    Exit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Request {
    Save { slot: u8, overwrite: bool },
    Load { slot: u8 },
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Sound {
    Cursor,
    Decide,
    Cancel,
    Warning,
    Complete,
}
impl Sound {
    pub fn id(self) -> u32 {
        match self {
            Self::Cursor => 0,
            Self::Decide => 1,
            Self::Cancel => 2,
            Self::Warning => 3,
            Self::Complete => 4,
        }
    }
}
/// One save's identity and age, for where the list opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveStamp {
    pub slot: u8,
    /// The memory-card image's header checksum; host saves have none.
    pub header_crc: Option<u32>,
    /// Seconds since 1970: the date the save records, else its file time.
    pub saved_at: u64,
}

/// The slot the list opens on: the save this game was loaded from or last
/// saved to, else the newest save, the later slot on a tie.
pub fn opening_slot(saves: &[SaveStamp], own_crc: Option<u32>) -> Option<u8> {
    let listed = || saves.iter().filter(|save| (1..=99).contains(&save.slot));
    own_crc
        .and_then(|own| listed().find(|save| save.header_crc == Some(own)))
        .or_else(|| listed().max_by_key(|save| (save.saved_at, save.slot)))
        .map(|save| save.slot)
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Input {
    /// Newly pressed buttons, distinct from repeat; only a fresh boundary press wraps.
    pub pressed: u16,
    /// Caller supplies the pad owner's directional repeat pulses (12/3).
    pub repeated: u16,
    /// Both PAF motion and window state transition have settled.
    pub animation_settled: bool,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveLoadWindow {
    mode: Mode,
    state: State,
    #[serde_as(as = "[_; SLOT_COUNT]")]
    slots: [SlotKind; SLOT_COUNT],
    selected: u8,
    first: u8,
    saved: bool,
    catalog_available: bool,
    #[serde_as(as = "[_; SLOT_COUNT]")]
    completed_slots: [bool; SLOT_COUNT],
    load_choice: LoadChoice,
    sounds: Vec<Sound>,
}
impl SaveLoadWindow {
    pub fn new(mode: Mode, selected_slot: u8) -> io::Result<Self> {
        if !(1..=99).contains(&selected_slot) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "save slot must be 1..=99",
            ));
        }
        Ok(Self {
            mode,
            state: State::Reading,
            slots: [SlotKind::Empty; SLOT_COUNT],
            selected: selected_slot,
            first: selected_slot.saturating_sub(3).clamp(1, 96),
            saved: false,
            catalog_available: false,
            completed_slots: [false; SLOT_COUNT],
            load_choice: LoadChoice::Continue,
            sounds: Vec::new(),
        })
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn saved_since_open(&self) -> bool {
        self.saved
    }
    pub fn catalog_available(&self) -> bool {
        self.catalog_available
    }
    pub fn set_completed_slots(&mut self, completed: [bool; SLOT_COUNT]) {
        self.completed_slots = completed;
    }
    pub fn completed_slots(&self) -> &[bool; SLOT_COUNT] {
        &self.completed_slots
    }
    pub fn load_choice(&self) -> LoadChoice {
        self.load_choice
    }
    pub fn take_sounds(&mut self) -> Vec<Sound> {
        std::mem::take(&mut self.sounds)
    }
    pub fn pending_sounds(&self) -> &[Sound] {
        &self.sounds
    }
    pub fn retained_sound_bytes(&self) -> usize {
        self.sounds.capacity() * std::mem::size_of::<Sound>()
    }
    pub fn state(&self) -> &State {
        &self.state
    }
    pub fn selected_slot(&self) -> u8 {
        self.selected
    }
    pub fn first_visible_slot(&self) -> u8 {
        self.first
    }
    pub fn visible_slots(&self) -> std::ops::RangeInclusive<u8> {
        self.first..=self.first + 3
    }
    pub fn slot_kind(&self, slot: u8) -> Option<SlotKind> {
        slot.checked_sub(1)
            .and_then(|i| self.slots.get(usize::from(i)))
            .copied()
    }
    pub fn set_catalog(&mut self, slots: [SlotKind; SLOT_COUNT]) -> io::Result<()> {
        if self.state != State::Reading {
            return Err(io::Error::other("catalog completion outside reading state"));
        }
        self.slots = slots;
        self.catalog_available = true;
        self.state = State::Select;
        Ok(())
    }
    /// Put the cursor on `slot`, with up to three slots above it in view.
    pub fn open_on(&mut self, slot: u8) {
        if (1..=99).contains(&slot) {
            self.selected = slot;
            self.first = slot.saturating_sub(3).clamp(1, 96);
        }
    }
    pub fn reading_failed(&mut self, message: String) -> io::Result<()> {
        if self.state != State::Reading {
            return Err(io::Error::other("catalog error outside reading state"));
        }
        self.state = State::Error(message);
        self.sounds.push(Sound::Warning);
        Ok(())
    }
    pub fn input(&mut self, input: Input) -> io::Result<Option<Request>> {
        if !input.animation_settled {
            return Ok(None);
        }
        let before = (self.state.clone(), self.selected, self.first);
        let result = self.input_owned(input)?;

        let sound = match &before.0 {
            State::Confirm { .. } | State::CompletedLoad { .. }
                if input.pressed & crate::pad::confirm_button() != 0 =>
            {
                Some(Sound::Decide)
            }
            State::Confirm { .. } | State::CompletedLoad { .. }
                if input.pressed & crate::pad::cancel_button() != 0 =>
            {
                Some(Sound::Cancel)
            }
            State::Select if input.pressed & crate::pad::confirm_button() != 0 => {
                Some(if self.state == State::Select {
                    Sound::Warning
                } else {
                    Sound::Decide
                })
            }
            State::Select if input.pressed & crate::pad::cancel_button() != 0 => {
                Some(Sound::Cancel)
            }
            State::Select if (before.1, before.2) != (self.selected, self.first) => {
                Some(Sound::Cursor)
            }
            State::Confirm { .. } | State::CompletedLoad { .. } if before.0 != self.state => {
                Some(Sound::Cursor)
            }
            State::Success | State::Error(_) if before.0 != self.state => Some(Sound::Decide),
            _ => None,
        };
        if let Some(sound) = sound {
            self.sounds.push(sound);
        }
        Ok(result)
    }
    fn input_owned(&mut self, input: Input) -> io::Result<Option<Request>> {
        // Directions are masked when a fresh non-direction press exists.
        let navigation = if input.pressed & 0xff0f != 0 {
            (input.pressed | input.repeated) & 0xff0f
        } else {
            input.pressed | input.repeated
        };
        match self.state.clone() {
            State::Select => {
                if input.pressed & crate::pad::confirm_button() != 0 {
                    let kind = self.slots[usize::from(self.selected - 1)];
                    let action = match (self.mode, kind) {
                        (_, SlotKind::Damaged) | (Mode::Load, SlotKind::Empty) => return Ok(None),
                        (Mode::Save, SlotKind::Empty) => Confirmation::NewSave,
                        (Mode::Save, SlotKind::Ready) => Confirmation::Overwrite,
                        (Mode::Load, SlotKind::Ready) => Confirmation::Load,
                    };
                    self.load_choice = LoadChoice::Continue;
                    self.state = if action == Confirmation::Load
                        && self.completed_slots[usize::from(self.selected - 1)]
                    {
                        State::CompletedLoad {
                            choice: LoadChoice::Continue,
                        }
                    } else {
                        State::Confirm {
                            action,
                            yes: action == Confirmation::Load,
                        }
                    };
                } else if input.pressed & crate::pad::cancel_button() != 0 {
                    if self.mode == Mode::Save && !self.saved {
                        self.state = State::Confirm {
                            action: Confirmation::ExitUnsaved,
                            yes: false,
                        };
                    } else {
                        self.state = State::Exit;
                        return Ok(Some(Request::Cancel));
                    }
                } else if navigation & PAD_PAGE_PREV != 0 {
                    self.page_prev(input.pressed & PAD_PAGE_PREV != 0);
                } else if navigation & PAD_PAGE_NEXT != 0 {
                    self.page_next(input.pressed & PAD_PAGE_NEXT != 0);
                } else if navigation & PAD_UP != 0 {
                    if self.selected > 1 {
                        self.selected -= 1;
                    } else if input.pressed & PAD_UP != 0 {
                        self.selected = 99;
                    }
                    self.keep_visible();
                } else if navigation & PAD_DOWN != 0 {
                    if self.selected < 99 {
                        self.selected += 1;
                    } else if input.pressed & PAD_DOWN != 0 {
                        self.selected = 1;
                    }
                    self.keep_visible();
                }
            }
            State::CompletedLoad { mut choice } => {
                // Confirm is tested before cancel; either one closes.
                if input.pressed & crate::pad::confirm_button() != 0 {
                    self.state = State::CompletedLoadClosing { choice };
                } else if input.pressed & crate::pad::cancel_button() != 0 {
                    self.state = State::CompletedLoadClosing {
                        choice: LoadChoice::Cancel,
                    };
                } else {
                    choice = match (choice, navigation & PAD_UP != 0, navigation & PAD_DOWN != 0) {
                        (LoadChoice::StrongFromStart, true, _) => LoadChoice::Continue,
                        (LoadChoice::Cancel, true, _) => LoadChoice::StrongFromStart,
                        (LoadChoice::Continue, false, true) => LoadChoice::StrongFromStart,
                        (LoadChoice::StrongFromStart, false, true) => LoadChoice::Cancel,
                        _ => choice,
                    };
                    self.state = State::CompletedLoad { choice };
                }
            }
            State::CompletedLoadClosing { choice } => {
                if choice == LoadChoice::Cancel {
                    self.state = State::Select;
                } else {
                    self.load_choice = choice;
                    self.state = State::Busy;
                    return Ok(Some(Request::Load {
                        slot: self.selected,
                    }));
                }
            }
            State::Confirm { action, mut yes } => {
                if input.pressed & crate::pad::confirm_button() != 0 {
                    self.state = State::ConfirmClosing { action, yes };
                } else if input.pressed & crate::pad::cancel_button() != 0 {
                    self.state = State::ConfirmClosing { action, yes: false };
                } else if navigation & PAD_UP != 0 {
                    yes = true;
                    self.state = State::Confirm { action, yes };
                } else if navigation & PAD_DOWN != 0 {
                    yes = false;
                    self.state = State::Confirm { action, yes };
                }
            }
            State::ConfirmClosing { action, yes } => {
                if !yes {
                    self.state = State::Select;
                } else if action == Confirmation::ExitUnsaved {
                    self.state = State::Exit;
                    return Ok(Some(Request::Cancel));
                } else {
                    self.state = State::Busy;
                    return Ok(Some(match action {
                        Confirmation::Load => Request::Load {
                            slot: self.selected,
                        },
                        _ => Request::Save {
                            slot: self.selected,
                            overwrite: action == Confirmation::Overwrite,
                        },
                    }));
                }
            }
            State::Success | State::Error(_) => {
                let cancel_enabled = self.mode == Mode::Save && self.state == State::Success;
                if input.pressed & crate::pad::confirm_button() != 0
                    || (cancel_enabled && input.pressed & crate::pad::cancel_button() != 0)
                {
                    return self.finish_notice();
                }
            }
            State::Reading | State::Busy | State::Exit => {}
        }
        Ok(None)
    }
    // Page movement retains the visible row.
    // At an end page it first moves to the end row; only a fresh press wraps.
    fn page_next(&mut self, fresh: bool) {
        if self.first < 96 {
            let row = self.selected - self.first;
            self.first = (self.first + 4).min(96);
            self.selected = self.first + row;
        } else if self.selected != 99 {
            self.selected = 99;
        } else if fresh {
            self.first = 1;
            self.selected = 1;
        }
    }
    fn page_prev(&mut self, fresh: bool) {
        if self.first > 1 {
            let row = self.selected - self.first;
            self.first = self.first.saturating_sub(4).max(1);
            self.selected = self.first + row;
        } else if self.selected != 1 {
            self.selected = 1;
        } else if fresh {
            self.first = 96;
            self.selected = 99;
        }
    }
    fn keep_visible(&mut self) {
        if self.selected < self.first {
            self.first = self.selected;
        }
        if self.selected > self.first + 3 {
            self.first = self.selected - 3;
        }
        self.first = self.first.clamp(1, 96);
    }
    pub fn complete(&mut self, result: Result<(), String>) -> io::Result<()> {
        if self.state != State::Busy {
            return Err(io::Error::other("IO completion outside busy state"));
        }
        // Load and save both play the warning sound on error and the
        // completion sound on success.
        self.sounds.push(if result.is_ok() {
            Sound::Complete
        } else {
            Sound::Warning
        });
        self.state = match result {
            Ok(()) => {
                if self.mode == Mode::Save {
                    self.saved = true;
                    self.slots[usize::from(self.selected - 1)] = SlotKind::Ready;
                }
                State::Success
            }
            Err(message) => State::Error(message),
        };
        Ok(())
    }
    /// Caller may acknowledge a rendered notice; no invented timeout is applied.
    pub fn finish_notice(&mut self) -> io::Result<Option<Request>> {
        match self.state {
            State::Success if self.mode == Mode::Load => {
                self.state = State::Exit;
                Ok(None)
            }
            State::Error(_) if !self.catalog_available => {
                self.state = State::Reading;
                Ok(None)
            }
            State::Success | State::Error(_) => {
                self.state = State::Select;
                Ok(None)
            }
            _ => Err(io::Error::other(
                "notice acknowledgement outside notice state",
            )),
        }
    }
    /// Original RMF message number; text edits are a separate user-requested layer.
    pub fn prompt_id(&self) -> Option<u16> {
        Some(match self.state {
            State::Select => {
                if self.mode == Mode::Save {
                    2
                } else {
                    11
                }
            }
            State::Confirm { action, .. } | State::ConfirmClosing { action, .. } => match action {
                Confirmation::NewSave => 5,
                Confirmation::Overwrite => 6,
                Confirmation::Load => 12,
                Confirmation::ExitUnsaved => 9,
            },
            State::CompletedLoad { choice } | State::CompletedLoadClosing { choice } => {
                match choice {
                    LoadChoice::Continue => 38,
                    LoadChoice::StrongFromStart => 37,
                    LoadChoice::Cancel => return None,
                }
            }
            State::Busy => {
                if self.mode == Mode::Save {
                    7
                } else {
                    13
                }
            }
            State::Success => {
                if self.mode == Mode::Save {
                    8
                } else {
                    14
                }
            }
            State::Reading => 1,
            State::Error(_) => {
                if self.mode == Mode::Save {
                    23
                } else {
                    22
                }
            }
            State::Exit => return None,
        })
    }
}
/// Card/platform wording replacements are passed explicitly by the source-text
/// owner. Other messages retain their exact original RMF strings.
pub fn adapted_text<'a>(id: u16, original: &'a str, replacements: &'a [(u16, String)]) -> &'a str {
    replacements
        .iter()
        .find(|(key, _)| *key == id)
        .map_or(original, |(_, text)| text.as_str())
}
#[cfg(test)]
#[path = "../../tests/unit/message/save_load_window/tests.rs"]
mod tests;
