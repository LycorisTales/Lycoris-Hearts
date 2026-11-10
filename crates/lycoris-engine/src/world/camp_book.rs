//! Camp Items "Read": CCampItemActWindow's book path and CCampBookViewWindow.
//!
//! USA step2_00:
//! - `CCampItemActWindow::OnPush` 0x407D40..0x407EA4: the Use row with
//!   `can_use` and item kind 4 fades to black (`SetColorFade(0, 0x80000000,
//!   15, 0x10)`), latches +0xF8 and plays `CCampSound` vt+0x20.
//! - `CCampItemActWindow::Work` 0x407894..0x4079B0: once the fade stops, the
//!   book index is item - 0x2A1 (negative aborts), every camp window is hidden
//!   (vt+0x28(0)), the cursor is held (+0x470 = 1) and the view is created.
//!   0x4079D0..0x407AAC: once the view stops working and the fade stops, it is
//!   deleted, the windows are shown again, the cursor released and the screen
//!   faded back in.
//! - `CCampBookViewWindow`: `Init` 0x3F79A0 (page 0; texture files 0x2B..0x2D
//!   into slots 13..15; talk slot 3 loads message data index + 10),
//!   `state_Loading` 0x3F7620 (page count = `GetRmfPacketNumber`, Setup PAF
//!   0x1D6, Update, fade in), `state_Run` 0x3F74C0 (Circle fades out and stops
//!   working; L1/R1 turn the page, Update, `CCampSound` vt+0x20), `Update`
//!   0x3F77E0 (text object 4 shows the page; arrows 0x1DA/0x1D8 exist while a
//!   previous/next page does).
use std::io;

pub const BOOK_ITEM_BASE: u16 = 0x2A1;
pub const BOOK_ITEM_KIND: u8 = 4;
/// `CCampBookMsg::GetMessageDataNumber` 0x4129A0: the book index plus 10.
pub const BOOK_MESSAGE_BASE: u16 = 10;
/// `CCampBookMsg::GetTalkSlot` 0x3F7790.
pub const BOOK_TALK_SLOT: u8 = 3;
pub const WINDOW_PAF: u16 = 0x1D6;
pub const NEXT_ARROW_PAF: u16 = 0x1D8;
pub const PREVIOUS_ARROW_PAF: u16 = 0x1DA;
/// The book's three page panels come from these texture files and slots.
pub const TEXTURE_FILES: [(u16, u16); 3] = [(0x2B, 13), (0x2C, 14), (0x2D, 15)];
pub const FADE_FRAMES: f32 = 15.0;
pub const FADE_FLAGS: u32 = 0x10;
/// Fade flag bit 0: a finished fade keeps its last colour (`IsWorkingFade`
/// 3) instead of releasing. Not retail's; see `apply_camp_book_effect`.
pub const FADE_HOLD: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampBookStage {
    /// Act +0xF8 set; waiting for the fade to black.
    Opening,
    /// The view exists (camp windows hidden); `state_Loading` waits for the
    /// talk data, then sets up the window and fades in.
    Loading,
    /// `state_Run`.
    Reading,
    /// Circle pressed: fading out, the view no longer working.
    Closing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampBook {
    pub item: u16,
    pub index: u16,
    pub stage: CampBookStage,
    /// View +0xD8.
    pub page: u16,
    /// View +0xDC, once the talk data is loaded.
    pub pages: Option<u16>,
    /// Frames since the view's Setup, for the window and arrow animations.
    shown_bits: u32,
    /// Frames each arrow (previous, next) has existed; `None` while absent.
    arrows_bits: [Option<u32>; 2],
}

/// What one Run asks its owner to do, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampBookEffect {
    /// `SetColorFade(from, to, 15, 0x10)`.
    Fade { from: u32, to: u32 },
    /// `CCampSound` vt+0x20.
    PageSound,
    /// The view was created: hide the camp windows and hold the cursor.
    Created,
    /// The view was deleted: show the windows, release the cursor.
    Deleted,
}

impl CampBook {
    /// OnPush's book branch. `None` when the item is not a book.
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

    /// Admit the talk data's packet count (`GetRmfPacketNumber`).
    pub fn admit_pages(&mut self, pages: u16) {
        if self.stage == CampBookStage::Loading && self.pages.is_none() {
            self.pages = Some(pages);
        }
    }

    /// One Run of Act Work and, once it exists, the view. `fade_working` is
    /// `IsWorkingFade(0) == 1`; `pressed` is the new-press word (Radi+0x54E).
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
                    // 0x4078D8..0x4078F0: a negative index clears +0xF8.
                    let Some(index) = self.item.checked_sub(BOOK_ITEM_BASE) else {
                        return Ok((effects, true));
                    };
                    self.index = index;
                    self.stage = CampBookStage::Loading;
                    effects.push(CampBookEffect::Created);
                }
            }
            CampBookStage::Loading => {
                // state_Loading 3F76E4..3F7774 stores GetRmfPacketNumber at
                // +0xDC without a test and goes on to state_Run. With 0 pages
                // Update shows neither arrow (3F7854, 3F78F4: page < -1 is
                // false), R1 never turns (3F75AC..3F75BC) and Circle closes.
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
                    if pressed & crate::pad::CIRCLE != 0 {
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

    /// Update 0x3F7854..0x3F797C: the previous arrow exists while page > 0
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

/// `CTalk::GetRmfPacketNumber` USA2EBD70 for one message-data container.
/// It returns the attached slot data's word +0x10 (2EBDDC, 2EBDF8) with no
/// check against the packets the file holds. The slot data starts at the
/// RMF magic (AttachData 2EC790 tests the magic at the data start), so the
/// word sits 0x10 past it. Without attached data the call returns -1
/// (2EBDB8, 2EBDF0); a negative count reads as no pages (page < count - 1 is
/// never true, 3F75B8, 3F78F8). A word past the end of the container reads
/// as 0.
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
