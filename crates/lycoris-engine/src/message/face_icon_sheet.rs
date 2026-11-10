//! `CCharaFaceIcon` (USA r_CharaFaceIcon.cpp, 315D30..317280): the sheet of
//! 64x64 character faces a party-select manager keeps at `manager+0x1188`
//! (ctor 3171C0 from `CPartySelectWindowManager`'s ctor 3A26F0). The cards
//! draw their portraits from it through `CCampObject::SetFaceIcon` 325830.
//!
//! The sheet is modelled slot by slot: which character each slot's entry
//! names, its `+0xC` (occupied) and `+0xD` (not used since the last
//! ResetUsedFlag) bytes, and which face's texels and palette the texture
//! holds. Disc time is not modelled (loads are instant in this port): the
//! face file counts as loaded at the first call that reads its load status
//! after the request, i.e. the second `DrawFaceIcon` on a sheet.

/// The most slots a sheet of this port's users holds: `InitFaceIcon(0xC0,
/// 0x40)` (window 20, 3A015C) has `(0xC0 >> 6) * (0x40 >> 6) * 2` = 6.
pub const MAX_SLOTS: usize = 6;

/// One face as the sheet names it: `(character, selector)`.
pub type Face = (u16, u8);

/// One 16-byte entry of `+0xC` plus what the texture holds for its cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceIconSlot {
    /// `+0x00` halfword and `+0x02` byte.
    pub character: u16,
    pub variant: u8,
    /// `+0x0C`: a face was compounded into the cell (GetEmptyIndex 316470
    /// skips it).
    pub occupied: bool,
    /// `+0x0D`: not asked for since the last ResetUsedFlag (316430);
    /// UpdateIcon (316320) clears such an entry.
    pub unused: bool,
    /// The face CompoundSIFData (3164C0) last wrote into the cell's texels.
    /// UpdateIcon clears the entry, not the texels.
    pub pixels: Option<Face>,
    /// The cell's 16 colours in the low CLUT buffer `+0x18`, written by
    /// CompoundSIFData (3167F8..316850).
    pub palette_low: Option<Face>,
    /// The cell's colours in the texture's CLUT (`+0x40`), copied from `+0x18`
    /// by UpdateIcon (31636C..316388) and by nothing else.
    pub palette: Option<Face>,
}

/// `CCharaFaceIcon`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceIconSheet {
    slots: [FaceIconSlot; MAX_SLOTS],
    /// `+0x04`, the entry count.
    len: u8,
    /// `+0x48 == 0`: LoadCharaFaceIconData (2A9760) has been asked. The ctor
    /// stores -1 (317224); InitFaceIcon and DeleteFaceIcon leave it alone.
    load_requested: bool,
    /// `+0x10`, set to the face's SIF format by the first CompoundSIFData on
    /// the sheet (3165A8..3165B4); DeleteFaceIcon clears it (316F0C).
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
    /// `CCharaFaceIcon::CCharaFaceIcon` USA3171C0: no entries, `+0x48 = -1`.
    pub const EMPTY: Self = Self {
        slots: [FaceIconSlot::EMPTY; MAX_SLOTS],
        len: 0,
        load_requested: false,
        format_known: false,
    };

    /// `CCharaFaceIcon::InitFaceIcon(width, height, ...)` USA316F30:
    /// DeleteFaceIcon, then `(width >> 6) * (height >> 6) * 2` entries, all
    /// with `+0xD = 1` and `+0xC = 0`, over a zeroed texture and CLUT.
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

    /// `SearchFaceIconInfo(character, variant)` USA3162A0: the first entry
    /// naming both, whose `+0xD` it clears.
    fn search(&mut self, character: u16, variant: u8) -> Option<usize> {
        let len = usize::from(self.len);
        let index = self.slots[..len]
            .iter()
            .position(|slot| slot.character == character && slot.variant == variant)?;
        self.slots[index].unused = false;
        Some(index)
    }

    /// `GetEmptyIndex` USA316470: the first entry with `+0xC == 0`, else the
    /// count.
    fn empty_index(&self) -> usize {
        let len = usize::from(self.len);
        self.slots[..len]
            .iter()
            .position(|slot| !slot.occupied)
            .unwrap_or(len)
    }

    /// `CCharaFaceIcon::DrawFaceIcon(character, variant)` USA3168B0. Answers
    /// its return value: 0 drawn, found or not yet loaded, 1 sheet full.
    ///
    /// The first call on a sheet (`+0x48 != 0`) only starts the face file's
    /// load (LoadCharaFaceIconData 2A9760, `+0x48` = LoadFile's 0) and draws
    /// nothing (3168DC..31692C); later calls go on only once the file's load
    /// status has bit 2 (316908..316914), which this port's instant load
    /// gives at once. A face already named on the sheet is only marked used
    /// (3162D8..3162E0). Otherwise the face goes to GetEmptyIndex's entry
    /// (316ABC); with every entry occupied, or before the first face set
    /// `+0x10` with the entry in the second half, nothing is drawn and 1 is
    /// answered (316AC4..316B0C). The face file's members are 4-bit faces
    /// (`+0x10 == 0x14`): an 8-bit face's 256 colours do not fit a sheet's
    /// 16 per entry and CompoundSIFData refuses it (3167D0..3167F0).
    ///
    /// The alias lookup (GetKodsIndexFromAlias 316984..3169B4, with the
    /// selector-1 fallback 3169D0..316A24) is not modelled: the engine holds
    /// no copy of disc file 205's alias table, so every face is taken as
    /// present under the selector asked for.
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
        // CompoundSIFData: +0x10 takes the face's format (3165B4), the texels
        // (316640..3167A0) and the 16 colours into +0x18 (3167F8..316850).
        self.format_known = true;
        let face = Some((character, variant));
        let slot = &mut self.slots[index];
        slot.pixels = face;
        slot.palette_low = face;
        // 316B60..316B98.
        slot.character = character;
        slot.variant = variant;
        slot.occupied = true;
        slot.unused = false;
        0
    }

    /// `CCharaFaceIcon::ResetUsedFlag` USA316430: every entry's `+0xD = 1`.
    pub fn reset_used_flag(&mut self) {
        let len = usize::from(self.len);
        for slot in &mut self.slots[..len] {
            slot.unused = true;
        }
    }

    /// `CCharaFaceIcon::UpdateIcon` USA316320: the whole low CLUT goes to the
    /// texture (ClutConvLowto32 + memcpy, 316368..316388), then every entry
    /// not used since ResetUsedFlag is cleared (3163C4..3163E0).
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

    /// `CCharaFaceIcon::GetFaceIconInfo` USA316210, as SetFaceIcon 325978
    /// calls it: SearchFaceIconInfo (marking the entry used), else the first
    /// entry naming the character under any selector. `None` leaves the
    /// card's sprite as it was (325984).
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

/// One card's face sprite: the cell `SetFaceIcon` (325830) last pointed it
/// at. `SetFaceIcon` with no entry for the character leaves it unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceSprite {
    pub cell: Option<u8>,
}

impl FaceSprite {
    /// `CCampObject::SetFaceIcon(character, variant)` USA325830 after its
    /// record read (32596C): GetFaceIconInfo, then the sprite's page and UV
    /// from the entry (3259A8..325A3C). Character 0 hides the sprite instead
    /// (325864..3258A4).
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
