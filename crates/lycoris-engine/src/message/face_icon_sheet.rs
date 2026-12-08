//! The sheet of 64x64 character faces a party-select manager keeps. The
//! cards draw their portraits from it.
//!
//! The sheet is modelled slot by slot: which character each slot's entry
//! names, its occupied and not-used-since-the-last-reset flags, and which
//! face's texels and palette the texture holds. Disc time is not modelled
//! (loads are instant here): the face file counts as loaded at the first call
//! that reads its load status after the request. A party-select manager asks
//! for it when it initialises; on any other sheet the first draw asks.

/// The most slots a sheet of this engine's users holds: a 0xC0 x 0x40 sheet
/// (window 20) has `(0xC0 >> 6) * (0x40 >> 6) * 2` = 6.
pub const MAX_SLOTS: usize = 6;

/// One face as the sheet names it: `(character, selector)`.
pub type Face = (u16, u8);

/// One 16-byte entry plus what the texture holds for its cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceIconSlot {
    /// The character number and its selector.
    pub character: u16,
    pub variant: u8,
    /// A face was compounded into the cell, so the empty-entry search skips
    /// it.
    pub occupied: bool,
    /// Not asked for since the last used-flag reset; the icon update clears
    /// such an entry.
    pub unused: bool,
    /// The face last compounded into the cell's texels. The icon update
    /// clears the entry, not the texels.
    pub pixels: Option<Face>,
    /// The cell's 16 colours in the low CLUT buffer, written when the face
    /// is compounded.
    pub palette_low: Option<Face>,
    /// The cell's colours in the texture's CLUT, copied from the low buffer
    /// by the icon update and by nothing else.
    pub palette: Option<Face>,
}

/// The character face-icon sheet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceIconSheet {
    slots: [FaceIconSlot; MAX_SLOTS],
    /// The entry count.
    len: u8,
    /// The face file's load has been asked for. A new sheet has not;
    /// initialising and deleting the sheet leave it alone.
    load_requested: bool,
    /// Set to the face's SIF format by the first face compounded on the
    /// sheet; deleting the sheet clears it.
    format_known: bool,
}

impl FaceIconSlot {
    pub const EMPTY: Self = Self {
        character: 0,
        variant: 0,
        occupied: false,
        unused: false,
        pixels: None,
        palette_low: None,
        palette: None,
    };
}

impl FaceIconSheet {
    /// A new sheet: no entries, and no load asked for.
    pub const EMPTY: Self = Self {
        slots: [FaceIconSlot::EMPTY; MAX_SLOTS],
        len: 0,
        load_requested: false,
        format_known: false,
    };

    /// Asks for the face file's load, as a party-select manager does when
    /// it initialises, so the sheet's first draw is a real one.
    pub fn request_load(&mut self) {
        self.load_requested = true;
    }

    /// Deletes the sheet, then makes `(width >> 6) * (height >> 6) * 2`
    /// entries, all unused and unoccupied, over a zeroed texture and CLUT.
    pub fn init(&mut self, width: u32, height: u32) {
        let count = ((width >> 6) * (height >> 6) * 2).min(MAX_SLOTS as u32);
        self.slots = [FaceIconSlot::default(); MAX_SLOTS];
        for slot in &mut self.slots[..count as usize] {
            slot.unused = true;
        }
        self.len = count as u8;
        self.format_known = false;
    }

    #[must_use]
    pub fn slots(&self) -> &[FaceIconSlot] {
        &self.slots[..usize::from(self.len)]
    }

    /// The first entry naming both, which it marks used.
    fn search(&mut self, character: u16, variant: u8) -> Option<usize> {
        let len = usize::from(self.len);
        let index = self.slots[..len]
            .iter()
            .position(|slot| slot.character == character && slot.variant == variant)?;
        self.slots[index].unused = false;
        Some(index)
    }

    /// The first unoccupied entry, else the count.
    fn empty_index(&self) -> usize {
        let len = usize::from(self.len);
        self.slots[..len]
            .iter()
            .position(|slot| !slot.occupied)
            .unwrap_or(len)
    }

    /// Draws a face onto the sheet. Answers 0 drawn, found or not yet
    /// loaded, 1 sheet full.
    ///
    /// Before the load is asked for, the call only asks for it. A face
    /// already named on the sheet is only marked used; otherwise it goes to
    /// the first empty entry. With every entry occupied, or before the first
    /// face set the format with the entry in the second half, nothing is drawn
    /// and 1 is answered. Faces are 4-bit (format 0x14), 16 colours per entry.
    /// The alias lookup is not modelled: every face is taken as present under
    /// the selector asked for.
    pub fn draw(&mut self, character: u16, variant: u8) -> i32 {
        if !self.load_requested {
            self.load_requested = true;
            return 0;
        }
        if self.search(character, variant).is_some() {
            return 0;
        }
        let len = usize::from(self.len);
        let index = self.empty_index();
        if index == len || (!self.format_known && index >= len / 2) {
            return 1;
        }
        // Compounding: the sheet takes the face's format, the cell the texels
        // and the low CLUT buffer the 16 colours.
        self.format_known = true;
        let face = Some((character, variant));
        let slot = &mut self.slots[index];
        slot.pixels = face;
        slot.palette_low = face;
        // The entry names the face, occupied and used.
        slot.character = character;
        slot.variant = variant;
        slot.occupied = true;
        slot.unused = false;
        0
    }

    /// Marks every entry unused.
    pub fn reset_used_flag(&mut self) {
        let len = usize::from(self.len);
        for slot in &mut self.slots[..len] {
            slot.unused = true;
        }
    }

    /// The whole low CLUT goes to the texture, then every entry not used since
    /// the last used-flag reset is cleared.
    pub fn update_icon(&mut self) {
        let len = usize::from(self.len);
        for slot in &mut self.slots[..len] {
            slot.palette = slot.palette_low;
            if slot.unused {
                slot.character = 0;
                slot.variant = 0;
                slot.occupied = false;
            }
        }
    }

    /// The face's entry, as a card's face sprite asks for it: the exact match
    /// (marking the entry used), else the first entry naming the character
    /// under any selector. `None` leaves the card's sprite as it was.
    pub fn face_icon_info(&mut self, character: u16, variant: u8) -> Option<usize> {
        if let Some(index) = self.search(character, variant) {
            return Some(index);
        }
        let len = usize::from(self.len);
        self.slots[..len]
            .iter()
            .position(|slot| slot.character == character)
    }

    /// The face a sprite on cell `index` shows: the cell's texels drawn with
    /// their own colours. A cell whose palette is not yet copied (or still
    /// holds another face's colours) shows no whole face, and the drawer
    /// leaves it out.
    #[must_use]
    pub fn shown(&self, index: usize) -> Option<Face> {
        let slot = self.slots().get(index)?;
        let face = slot.pixels?;
        (slot.palette == Some(face)).then_some(face)
    }
}

/// One card's face sprite: the cell it was last pointed at. Setting a face
/// with no entry for the character leaves it unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceSprite {
    pub cell: Option<u8>,
}

impl FaceSprite {
    /// Points the sprite at the face's entry, from which it takes its page
    /// and UV. Character 0 hides the sprite instead.
    pub fn set_face_icon(&mut self, sheet: &mut FaceIconSheet, character: u16, variant: u8) {
        if character == 0 {
            self.cell = None;
            return;
        }
        if let Some(index) = sheet.face_icon_info(character, variant) {
            self.cell = u8::try_from(index).ok();
        }
    }

    /// The face this sprite draws this Run.
    #[must_use]
    pub fn shown(&self, sheet: &FaceIconSheet) -> Option<Face> {
        sheet.shown(usize::from(self.cell?))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/face_icon_sheet/tests.rs"]
mod tests;
