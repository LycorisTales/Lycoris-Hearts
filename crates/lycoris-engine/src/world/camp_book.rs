//! Camp Items "Read": the item action window's book path and the book view.
//!
//! Using an item of kind 4 fades to black (from 0 to 0x80000000 over 15
//! frames, flags 0x10) and plays the camp's page sound. Once the fade stops,
//! the book index is item - 0x2A1 (negative aborts), every camp window is
//! hidden, the cursor is held and the view is created: page 0, texture files
//! 0x2B..0x2D into slots 13..15, talk slot 3 loading message data index + 10.
//! Loading takes the page count from the talk data, sets up PAF 0x1D6 and
//! fades in; while reading, L1/R1 turn the page and cancel fades out. Text
//! object 4 shows the page, and arrows 0x1DA/0x1D8 exist while a previous or
//! next page does. When the view stops working and the fade stops, it is
//! deleted, the windows are shown, the cursor released and the screen fades in.
use std::io;

pub const BOOK_ITEM_BASE: u16 = 0x2A1;
pub const BOOK_ITEM_KIND: u8 = 4;
/// The book's message data number: the book index plus 10.
pub const BOOK_MESSAGE_BASE: u16 = 10;
/// The talk slot the book's message data loads into.
pub const BOOK_TALK_SLOT: u8 = 3;
pub const WINDOW_PAF: u16 = 0x1D6;
pub const NEXT_ARROW_PAF: u16 = 0x1D8;
pub const PREVIOUS_ARROW_PAF: u16 = 0x1DA;
/// The book's three page panels come from these texture files and slots.
pub const TEXTURE_FILES: [(u16, u16); 3] = [(0x2B, 13), (0x2C, 14), (0x2D, 15)];
pub const FADE_FRAMES: f32 = 15.0;
pub const FADE_FLAGS: u32 = 0x10;
/// Fade flag bit 0: a finished fade keeps its last colour (fade state 3)
/// instead of releasing; see `apply_camp_book_effect`.
pub const FADE_HOLD: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampBookStage {
    /// The action latched; waiting for the fade to black.
    Opening,
    /// The view exists (camp windows hidden); loading waits for the talk data,
    /// then sets up the window and fades in.
    Loading,
    /// Reading pages.
    Reading,
    /// Cancel pressed: fading out, the view no longer working.
    Closing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampBook {
    pub item: u16,
    pub index: u16,
    pub stage: CampBookStage,
    /// The current page.
    pub page: u16,
    /// The page count, once the talk data is loaded.
    pub pages: Option<u16>,
    /// Frames since the view's Setup, for the window and arrow animations.
    shown_bits: u32,
    /// Frames each arrow (previous, next) has existed; `None` while absent.
    arrows_bits: [Option<u32>; 2],
}

/// What one Run asks its owner to do, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampBookEffect {
    /// A colour fade `(from, to, 15, 0x10)`.
    Fade { from: u32, to: u32 },
    /// The camp's page-turn sound.
    PageSound,
    /// The view was created: hide the camp windows and hold the cursor.
    Created,
    /// The view was deleted: show the windows, release the cursor.
    Deleted,
}

impl CampBook {
    /// The push handler's book branch. `None` when the item is not a book.
    #[must_use]
    pub fn open(item: u16, kind: u8, can_use: bool) -> Option<(Self, CampBookEffect)> {
        if kind != BOOK_ITEM_KIND || !can_use {
            return None;
        }
        Some((
            Self {
                item,
                index: 0,
                stage: CampBookStage::Opening,
                page: 0,
                pages: None,
                shown_bits: 0f32.to_bits(),
                arrows_bits: [None; 2],
            },
            CampBookEffect::Fade {
                from: 0,
                to: 0x8000_0000,
            },
        ))
    }

    #[must_use]
    pub fn message(&self) -> u16 {
        self.index + BOOK_MESSAGE_BASE
    }

    /// Whether the view (and so the book window) exists.
    #[must_use]
    pub fn view_present(&self) -> bool {
        !matches!(self.stage, CampBookStage::Opening)
    }

    /// Whether the window has been set up (Loading has finished).
    #[must_use]
    pub fn window_shown(&self) -> bool {
        matches!(self.stage, CampBookStage::Reading | CampBookStage::Closing)
    }

    #[must_use]
    pub fn shown_clock(&self) -> f32 {
        f32::from_bits(self.shown_bits)
    }

    /// Previous-page (0x1DA) and next-page (0x1D8) arrow clocks.
    #[must_use]
    pub fn arrow_clocks(&self) -> [Option<f32>; 2] {
        self.arrows_bits.map(|bits| bits.map(f32::from_bits))
    }

    /// Admit the talk data's packet count.
    pub fn admit_pages(&mut self, pages: u16) {
        if self.stage == CampBookStage::Loading && self.pages.is_none() {
            self.pages = Some(pages);
        }
    }

    /// One Run of the item action and, once it exists, the view.
    /// `fade_working` is the colour fade still running; `pressed` is the
    /// new-press word.
    pub fn run(
        &mut self,
        fade_working: bool,
        pressed: u16,
        sync: f32,
    ) -> io::Result<(Vec<CampBookEffect>, bool)> {
        let mut effects = Vec::new();
        let mut finished = false;
        match self.stage {
            CampBookStage::Opening => {
                if !fade_working {
                    // A negative index clears the action latch.
                    let Some(index) = self.item.checked_sub(BOOK_ITEM_BASE) else {
                        return Ok((effects, true));
                    };
                    self.index = index;
                    self.stage = CampBookStage::Loading;
                    effects.push(CampBookEffect::Created);
                }
            }
            CampBookStage::Loading => {
                // Loading stores the packet count without a test and goes on
                // to reading. With 0 pages neither arrow shows (page < -1 is
                // false), R1 never turns and cancel closes.
                if !fade_working && self.pages.is_some() {
                    self.stage = CampBookStage::Reading;
                    self.update_arrows();
                    effects.push(CampBookEffect::Fade {
                        from: 0x8000_0000,
                        to: 0,
                    });
                }
            }
            CampBookStage::Reading => {
                if !fade_working {
                    let pages = self.pages.unwrap_or(1);
                    if pressed & crate::pad::cancel_button() != 0 {
                        self.stage = CampBookStage::Closing;
                        effects.push(CampBookEffect::Fade {
                            from: 0,
                            to: 0x8000_0000,
                        });
                    } else if pressed & crate::pad::L1 != 0 {
                        if self.page > 0 {
                            self.page -= 1;
                            self.update_arrows();
                            effects.push(CampBookEffect::PageSound);
                        }
                    } else if pressed & crate::pad::R1 != 0 && self.page + 1 < pages {
                        self.page += 1;
                        self.update_arrows();
                        effects.push(CampBookEffect::PageSound);
                    }
                }
            }
            CampBookStage::Closing => {
                if !fade_working {
                    effects.push(CampBookEffect::Deleted);
                    effects.push(CampBookEffect::Fade {
                        from: 0x8000_0000,
                        to: 0,
                    });
                    finished = true;
                }
            }
        }
        if self.window_shown() {
            self.shown_bits = (self.shown_clock() + sync).to_bits();
            for bits in self.arrows_bits.iter_mut().flatten() {
                *bits = (f32::from_bits(*bits) + sync).to_bits();
            }
        }
        Ok((effects, finished))
    }

    /// The previous arrow exists while page > 0
    /// and the next arrow while page < count - 1; each new one starts at 0.
    fn update_arrows(&mut self) {
        let pages = self.pages.unwrap_or(1);
        let wanted = [self.page > 0, self.page + 1 < pages];
        for (bits, wanted) in self.arrows_bits.iter_mut().zip(wanted) {
            match (bits.is_some(), wanted) {
                (false, true) => *bits = Some(0f32.to_bits()),
                (true, false) => *bits = None,
                _ => {}
            }
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.item));
        fold(u32::from(self.index));
        fold(self.stage as u32);
        fold(u32::from(self.page));
        fold(self.pages.map_or(u32::MAX, u32::from));
        fold(self.shown_bits);
        for bits in self.arrows_bits {
            fold(bits.unwrap_or(u32::MAX));
        }
    }
}

/// The packet count of one message-data container: the slot data's word
/// +0x10, with no check against the packets the file holds. The slot data
/// starts at the RMF magic, so the word sits 0x10 past it. Without attached
/// data the count is -1, and a negative count reads as no pages (page <
/// count - 1 is never true). A word past the end of the container reads as 0.
pub fn rmf_packet_count(container: &[u8]) -> u16 {
    let Some(at) = lycoris_formats::rmf::find_magic(container) else {
        return 0;
    };
    let mut word = [0u8; 4];
    for (index, byte) in word.iter_mut().enumerate() {
        *byte = container.get(at + 0x10 + index).copied().unwrap_or(0);
    }
    i32::from_le_bytes(word).clamp(0, i32::from(u16::MAX)) as u16
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_book/tests.rs"]
mod tests;
