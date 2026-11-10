//! `CTextMessage`'s two pools, shared by every text the console draws with
//! `gpCTMessage`: 255 message slots (`_MES_DATA*` at `+0x04..+0x400`, slot 0
//! is the template) and 192 glyph cells (8 bytes each at `+0x428`).
//!
//! The port draws text from laid pages; this module only keeps the console's
//! accounting so a text user can tell when the console would have dropped a
//! message (no slot: `TextOut` answers -1) or a glyph (no cell: `PutText`
//! skips its sprite).

/// `GetSlot` USA2BA578..2BA5B0: slots 1..0xFF; 0x100 or more is no slot.
pub const SLOT_LIMIT: usize = 0x100;

/// `PutText` USA2B93E8 and `RefreshCache` 2B8D14: 0xC0 cells.
pub const CELL_COUNT: usize = 0xC0;

/// `PutText` USA2B93C8: each cell carries up to five message ids.
pub const CELL_IDS: usize = 5;

/// An unused cell (`Initilize` USA2BA858..2BA864 fills the array with 0xFF).
pub const CELL_FREE: u64 = u64::MAX;

/// Bit 23 (`+0x42A & 0x80`): the cell lost its last id and goes at the next
/// `RefreshCache`.
pub const CELL_STALE: u64 = 0x0080_0000;

/// `PutText` USA2B9378..2B937C compares the low 23 bits with the glyph key.
pub const CELL_KEY_MASK: u64 = 0x007F_FFFF;

/// `ClearTextCache` USA2BA0B4: an id whose byte is all ones is an empty
/// id position.
const ID_EMPTY: u64 = 0xFF;

/// The id every `CTalk` message carries: `SetDefaultTextParam` USA2EB76C..
/// 2EB774 stores 1 in the template's `+0x0D`, `_CbSentence` and
/// `CreateBalloonMessage` copy the running message's, and every `CTalk`
/// release clears id 1 (`_CbSentence` 2F1C78, `_CbEnd` 2F31A4, `WipeMessage`
/// 2EB160, `ReleaseBalloonMessage` 2F0CCC).
pub const TALK_TEXT_ID: u8 = 1;

/// The id of the message box's two messages: `CMessageBoxWindow::Run`
/// stores 0x16 in the template's `+0x0D` before each `RmfStartSimple`
/// (USA2FE590/2FE5C0 for the question, 2FEB90/2FEBC0 for the options), and
/// `Delete` clears that id (`ClearByID` 2FDA20, `ClearTextCache` 2FDA30).
pub const MESSAGE_BOX_TEXT_ID: u8 = 0x16;

/// The id of `CRadiScript::Command_8f`'s text: 0xFA in the template's
/// `+0x0D` (USA2D953C..2D955C); sub-mode 7 clears it (`ClearByID` 2D9624,
/// `ClearTextCache` 2D9634).
pub const DEBUG_TEXT_ID: u8 = 0xFA;

/// One release a text user makes on the pool where the port cannot reach it
/// at once (a window Run): applied in order before the frame's
/// `RefreshCache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextPoolOp {
    /// `CTextMessage::Clear` USA2B9F80.
    Clear(i32),
    /// `CTextMessage::ClearByID` USA2B9EC0.
    ClearById(i32),
    /// `CTextMessage::ClearTextCache` USA2BA060.
    ClearTextCache(i32),
}

/// What [`TextPool::name_plate_text`] left a name plate with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NamePlateText {
    /// The message's slot; 0 for none.
    pub slot: i32,
    /// Glyph index bits with no cell (all bits: no message at all).
    pub dropped: u32,
    /// SetText* ended in `Clear`: the plate is hidden.
    pub cleared: bool,
}

/// What `PutText` did with one glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GlyphCell {
    /// A cell already held the glyph for this id or had a free id position
    /// (USA2B9620..2B9650).
    Cached(usize),
    /// The first free cell took the glyph (USA2B94E0..2B9548, `+0xA68` += 1).
    Uploaded(usize),
    /// Neither: no sprite, the pen moves one glyph box and the budget is spent
    /// (USA2B9408 -> 2B9850..2B9894).
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextPool {
    /// `+0x04..+0x400`: the id (`_MES_DATA+0x0D`) of each live message;
    /// index 0 is the template and never live.
    slots: Vec<Option<u8>>,
    /// `+0x428..+0xA28`.
    cells: Vec<u64>,
    /// `+0xA68`: cells uploaded since the last `RefreshCache`, which resets
    /// it to the number of cells still held.
    uploads: u16,
}

impl Default for TextPool {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPool {
    /// `CTextMessage::Initilize` USA2BA720: every slot cleared (2BA76C),
    /// every cell free (2BA858..2BA864), `+0xA68` = 0 (2BA868).
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: vec![None; SLOT_LIMIT],
            cells: vec![CELL_FREE; CELL_COUNT],
            uploads: 0,
        }
    }

    fn fix_shape(&mut self) {
        // A state written before the pool existed deserialises empty.
        if self.slots.len() != SLOT_LIMIT {
            self.slots.resize(SLOT_LIMIT, None);
        }
        if self.cells.len() != CELL_COUNT {
            self.cells.resize(CELL_COUNT, CELL_FREE);
        }
    }

    /// `CTextMessage::GetSlot` USA2BA550. `n > 0` takes slot `n` whatever it
    /// holds (2BA564, 2BA5A0); otherwise the first empty slot of 1..0xFF
    /// (2BA56C..2BA58C). No slot (2BA5A8..2BA5B4) answers -1. The new
    /// message is a copy of the template, so it carries the template's id.
    pub fn get_slot(&mut self, n: i32, id: u8) -> i32 {
        self.fix_shape();
        let slot = if n > 0 {
            usize::try_from(n).unwrap_or(usize::MAX)
        } else {
            (1..SLOT_LIMIT)
                .find(|&slot| self.slots[slot].is_none())
                .unwrap_or(SLOT_LIMIT)
        };
        if slot >= SLOT_LIMIT {
            return -1;
        }
        self.slots[slot] = Some(id);
        slot as i32
    }

    /// The slot half of `CTextMessage::TextOut` USA2B99D0: `GetSlot(0)`
    /// (2B9A00); a negative answer is returned as -1 and nothing is created
    /// (2B9A08..2B9A14).
    pub fn text_out(&mut self, id: u8) -> i32 {
        self.get_slot(0, id)
    }

    /// `CTextMessage::Clear` USA2B9F80: 0x100 or more does nothing
    /// (2B9F98); `n <= 0` frees slots 1..0xFF (2B9FA4..2B9FB0), otherwise
    /// slot `n` (2B9FB8). `PutText`'s own release of the message it runs
    /// (result 0x800 with low byte 2, 2B98A0..2B9908) is the same as `n > 0`.
    pub fn clear(&mut self, n: i32) {
        self.fix_shape();
        if n >= SLOT_LIMIT as i32 {
            return;
        }
        if n <= 0 {
            for slot in &mut self.slots[1..] {
                *slot = None;
            }
        } else if let Some(slot) = self.slots.get_mut(n as usize) {
            *slot = None;
        }
    }

    /// `CTextMessage::ClearByID` USA2B9EC0: every live slot of 1..0xFF whose
    /// id is `id`, or every live slot for a negative id (2B9EF4..2B9F00).
    pub fn clear_by_id(&mut self, id: i32) {
        self.fix_shape();
        for slot in &mut self.slots[1..] {
            if let Some(owner) = *slot
                && (i32::from(owner) == id || id < 0)
            {
                *slot = None;
            }
        }
    }

    /// `CTextMessage::ClearTextCache` USA2BA060. A negative id or 0xFF and
    /// above writes `0x0080_0000` to every cell (2BA070..2BA0A0): stale, key
    /// 0, ids all 0. Otherwise, per cell, the first id position holding `id`
    /// becomes 0xFF (2BA0D0..2BA0E8) and a cell whose five positions are all
    /// 0xFF is marked stale (2BA100..2BA11C).
    pub fn clear_text_cache(&mut self, id: i32) {
        self.fix_shape();
        if !(0..0xFF).contains(&id) {
            for cell in &mut self.cells {
                *cell = CELL_STALE;
            }
            return;
        }
        const ALL_IDS: u64 = 0xFFFF_FFFF_FF00_0000;
        let id = id as u64;
        for cell in &mut self.cells {
            for position in 0..CELL_IDS {
                let shift = 24 + 8 * position;
                if (*cell >> shift) & 0xFF == id {
                    *cell |= ID_EMPTY << shift;
                    break;
                }
            }
            if *cell & ALL_IDS == ALL_IDS {
                *cell |= CELL_STALE;
            }
        }
    }

    /// `CTextMessage::RefreshCache` USA2B8CD0, the last thing
    /// `CRadiSceneAfter::Run` does with text each frame (2C4F20): a stale
    /// cell becomes free (2B8CF4..2B8D04) and `+0xA68` becomes the number of
    /// cells still held (2B8D08, 2B8D24).
    pub fn refresh_cache(&mut self) {
        self.fix_shape();
        let mut held = 0u16;
        for cell in &mut self.cells {
            if *cell == CELL_FREE {
                continue;
            }
            if *cell & CELL_STALE != 0 {
                *cell = CELL_FREE;
            } else {
                held = held.wrapping_add(1);
            }
        }
        self.uploads = held;
    }

    /// `PutText`'s cell search for one glyph, USA2B9340..2B9408 and its two
    /// outcomes 2B94A0..2B9548 / 2B9620..2B9650.
    pub fn put_glyph(&mut self, id: u8, key: u32) -> GlyphCell {
        self.fix_shape();
        let key = u64::from(key);
        let mut free: Option<usize> = None;
        let mut found: Option<(usize, usize)> = None;
        'cells: for (index, &cell) in self.cells.iter().enumerate() {
            // 2B9360..2B9374: the first all-ones cell is remembered and not
            // compared; a later one is compared like any other cell.
            if free.is_none() && cell == CELL_FREE {
                free = Some(index);
                continue;
            }
            if cell & CELL_KEY_MASK != key {
                continue;
            }
            // 2B9388..2B93D4: the five id bytes from bit 24 up; the first
            // that is this message's id or 0xFF.
            let mut ids = cell >> 24;
            for position in 0..CELL_IDS {
                let byte = ids & 0xFF;
                if byte == u64::from(id) || byte == ID_EMPTY {
                    found = Some((index, position));
                    break 'cells;
                }
                ids >>= 8;
            }
        }
        if let Some((index, position)) = found {
            // 2B962C..2B9644 clear bit 23; 2B9648..2B9650 store the id.
            let shift = 24 + 8 * position;
            let cell = &mut self.cells[index];
            *cell &= !CELL_STALE;
            *cell = (*cell & !(0xFF << shift)) | (u64::from(id) << shift);
            return GlyphCell::Cached(index);
        }
        let Some(index) = free else {
            return GlyphCell::Dropped;
        };
        // 2B94E0..2B9530: ids 4..1 all ones, id 0 = this id, the key below.
        self.cells[index] = 0xFFFF_FFFF_0000_0000 | (u64::from(id) << 24) | key;
        self.uploads = self.uploads.wrapping_add(1);
        GlyphCell::Uploaded(index)
    }

    pub fn apply(&mut self, op: TextPoolOp) {
        match op {
            TextPoolOp::Clear(slot) => self.clear(slot),
            TextPoolOp::ClearById(id) => self.clear_by_id(id),
            TextPoolOp::ClearTextCache(id) => self.clear_text_cache(id),
        }
    }

    /// `PutText` run to the end of a message `TextOut` made with speed 0:
    /// `TextOut` sets `+0x0F` bit 2 and calls `PutText` at once
    /// (USA2B9BC8..2B9BEC), and with that bit the loop at 2B9938..2B9948
    /// does not stop on the budget, so every glyph looks for its cell now,
    /// in stream order. `page` is the message laid with no glyph dropped
    /// (which glyphs come in which order does not depend on the drops).
    /// Answers the draw indices that found no cell.
    pub fn page_glyph_cells(
        &mut self,
        id: u8,
        page: &super::layout::LaidPage,
    ) -> std::collections::BTreeSet<usize> {
        let mut dropped = std::collections::BTreeSet::new();
        for draw_index in 0..page.drawn {
            let Some(placed) = page.placed(draw_index).copied() else {
                continue;
            };
            if placed.kind != super::layout::DrawKind::Glyph {
                continue;
            }
            let key = glyph_key(placed.word, placed.font_page);
            if self.put_glyph(id, key) == GlyphCell::Dropped {
                dropped.insert(draw_index);
            }
        }
        dropped
    }

    /// `CNameWindowPrimitive`'s text on the pool, from Disp's SetText*
    /// (USA2F6560..2F65A0), for a plate whose Init gave it `id`:
    /// - id 0: SetTextSimple (2F5C74) and SetTextCharaName (2F5DC8) return.
    /// - simple: RmfStartSimple makes the message (template id `+0x0D` =
    ///   id, 2F5CC4); -1 -> `Clear` (2F5D90). Its glyphs come from a packet
    ///   the engine does not lay here, so their cells are not looked up.
    /// - character name: character 0 returns (2F5DD0); no name words ->
    ///   `Clear` (2F5F90 -> 2F6008); else TextOut of the words with speed 0
    ///   (2F5FE8), whose PutText runs at once and looks every glyph up
    ///   (font page 1, 2F5E0C); a -1 slot makes no sprites.
    /// - `_SetText` 2F58C0 returns when no sprite was made; an anonymous
    ///   plate then drops its id (ClearByID / ClearTextCache, 2F5AF4 /
    ///   2F5B04) and shows three `？` (TextOutforSJIS 2F5C20).
    ///
    /// `name` is `None` when the engine does not hold the words (the slot is
    /// still taken). `question` is the font's glyph word for `？`.
    pub fn name_plate_text(
        &mut self,
        id: u8,
        param: &super::window::NameDispParam,
        question: Option<u16>,
    ) -> NamePlateText {
        let mut answer = NamePlateText::default();
        if id == 0 {
            return answer;
        }
        let made_sprites;
        if param.simple {
            let slot = self.text_out(id);
            if slot < 0 {
                answer.cleared = true;
                return answer;
            }
            answer.slot = slot;
            made_sprites = true;
        } else {
            if param.character == 0 {
                answer.dropped = u32::MAX;
                return answer;
            }
            let words: Option<Vec<u16>> = param
                .name
                .map(|name| name.iter().copied().take_while(|word| *word != 0).collect());
            if words.as_ref().is_some_and(Vec::is_empty) {
                answer.cleared = true;
                return answer;
            }
            let slot = self.text_out(id);
            if slot < 0 {
                answer.dropped = u32::MAX;
                return answer;
            }
            answer.slot = slot;
            let mut drawn = 0usize;
            if let Some(words) = words {
                for (index, word) in words.iter().enumerate() {
                    if self.put_glyph(id, glyph_key(*word, 1)) == GlyphCell::Dropped {
                        answer.dropped |= 1 << index;
                    } else {
                        drawn += 1;
                    }
                }
                made_sprites = drawn != 0;
            } else {
                made_sprites = true;
            }
        }
        if !made_sprites || !param.anonymous {
            return answer;
        }
        self.clear_by_id(i32::from(id));
        self.clear_text_cache(i32::from(id));
        answer.dropped = 0;
        let slot = self.text_out(id);
        if slot < 0 {
            answer.slot = 0;
            answer.dropped = u32::MAX;
            return answer;
        }
        answer.slot = slot;
        if let Some(word) = question {
            for index in 0..3 {
                if self.put_glyph(id, glyph_key(word, 1)) == GlyphCell::Dropped {
                    answer.dropped |= 1 << index;
                }
            }
        }
        answer
    }

    /// The pool as digest words: each live slot's index and id, every
    /// cell's two halves, then `+0xA68`.
    #[must_use]
    pub fn digest_words(&self) -> Vec<u32> {
        let mut words = Vec::with_capacity(2 * CELL_COUNT + 16);
        for (slot, id) in self.slots.iter().enumerate() {
            if let Some(id) = id {
                words.push(((slot as u32) << 8) | u32::from(*id));
            }
        }
        words.push(u32::MAX);
        for cell in &self.cells {
            words.push(*cell as u32);
            words.push((*cell >> 32) as u32);
        }
        words.push(u32::from(self.uploads));
        words
    }

    /// Whether `slot` holds a live message.
    #[must_use]
    pub fn slot_live(&self, slot: i32) -> bool {
        usize::try_from(slot)
            .ok()
            .and_then(|slot| self.slots.get(slot))
            .is_some_and(Option::is_some)
    }

    #[must_use]
    pub fn live_slots(&self) -> usize {
        self.slots
            .iter()
            .skip(1)
            .filter(|slot| slot.is_some())
            .count()
    }

    /// Cells that are neither free nor stale.
    #[must_use]
    pub fn held_cells(&self) -> usize {
        self.cells
            .iter()
            .filter(|&&cell| cell != CELL_FREE && cell & CELL_STALE == 0)
            .count()
    }

    #[must_use]
    pub fn cell(&self, index: usize) -> Option<u64> {
        self.cells.get(index).copied()
    }

    /// `+0xA68`.
    #[must_use]
    pub fn uploads(&self) -> u16 {
        self.uploads
    }
}

/// `PutText` USA2B92B0..2B92E8: the glyph word's low byte less 0x10, plus
/// 0xF0 per step of the high byte's low six bits, the high byte's top two
/// bits at bits 14..15 and the message's font page (`+0x0C`) from bit 16.
#[must_use]
pub fn glyph_key(word: u16, font_page: u8) -> u32 {
    let [low, high] = word.to_le_bytes();
    let code = u32::from(low)
        .wrapping_sub(0x10)
        .wrapping_add(u32::from(high & 0x3F) * 0xF0);
    code | (u32::from(high & 0xC0) << 8) | (u32::from(font_page) << 16)
}

/// The font page every `CCampMsgObject` setter writes into the template's
/// `+0x0C` before `SetMsg` (SetCharaName USA323AD4, SetRmfMsg 3244C4).
pub const CAMP_FONT_PAGE: u8 = 1;

/// `CCampWindow`'s message ids per window (`+0xA4..+0xB0`; GetMsgID
/// USA320F40 answers -1 for an index of 4 or more).
pub const CAMP_WINDOW_IDS: usize = 4;

/// `CCampMsgIDManager`, the id bitmap a `CCampWindowManager` holds at
/// `+0x18` (`+0x18` count, `+0x1C` words, `+0x20` bits, `+0x24` own-bits
/// flag, `+0x2C` first id, `+0x30` set up). Every `CCampWindow` added to the
/// manager (`Add` USA2F6B24 stores it at the window's `+0xC4`) takes its
/// message ids here.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampMsgIds {
    /// `+0x30`: GetMsgID answers -1 without it (USA320F98).
    pub enabled: bool,
    /// `+0x18`: ids the bitmap holds.
    pub count: i32,
    /// `+0x2C`: the id of bit 0.
    pub base: i32,
    /// `+0x20`: one bit per id, set while a window holds it.
    bits: Vec<u64>,
}

impl CampMsgIds {
    /// `CRadiCampBasic::state_Loading` USA410F34..410FE4 (step2_00): any old
    /// bits go, then 0x1B ids in one 64-bit word, all clear, first id 1,
    /// `+0x30` set.
    #[must_use]
    pub fn camp() -> Self {
        Self::with(0x1B, 1)
    }

    #[must_use]
    pub fn with(count: i32, base: i32) -> Self {
        let words = usize::try_from(count.max(0))
            .unwrap_or(0)
            .div_ceil(64)
            .max(1);
        Self {
            enabled: true,
            count,
            base,
            bits: vec![0; words],
        }
    }

    /// GetMsgID's search, USA320F98..321010: the first clear bit of
    /// `0..count` is set and answered as `bit + base`; none, or no bitmap,
    /// answers -1.
    fn take(&mut self) -> i32 {
        if !self.enabled {
            return -1;
        }
        for bit in 0..self.count.max(0) {
            let word = (bit >> 6) as usize;
            let mask = 1u64 << (bit & 0x3F);
            let Some(held) = self.bits.get_mut(word) else {
                break;
            };
            if *held & mask == 0 {
                *held |= mask;
                return bit + self.base;
            }
        }
        -1
    }

    /// ClearMsgCache's release of one id, USA320DE4..320E2C: only with the
    /// bitmap set up and a non-negative id.
    fn free(&mut self, id: i32) {
        if !self.enabled || id < 0 {
            return;
        }
        let bit = id.wrapping_sub(self.base);
        let word = ((bit as u32) >> 6) as usize;
        if let Some(held) = self.bits.get_mut(word) {
            *held &= !(1u64 << (bit & 0x3F));
        }
    }

    /// Whether `id` is held (for tests and digests).
    #[must_use]
    pub fn held(&self, id: i32) -> bool {
        let bit = id.wrapping_sub(self.base);
        if bit < 0 || bit >= self.count {
            return false;
        }
        self.bits
            .get((bit >> 6) as usize)
            .is_some_and(|word| word & (1u64 << (bit & 0x3F)) != 0)
    }
}

/// One `CCampMsgObject`'s message: `CMessageSprites` at `+0x18`, whose `+4`
/// (the object's `+0x1C`) is the slot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampMsgText {
    /// The slot `SetMsg` made (`+0x1C`); -1 for none (ctor USA325354).
    pub slot: i32,
    /// A message was made: `TextOut` answered a slot. Without one `SetMsg`
    /// attaches no sprites (USA2EAB08..2EAB0C) and nothing is drawn.
    pub shown: bool,
    /// Draw indices (glyphs and `01` spaces, in stream order) of the glyphs
    /// that found no cell: no sprite, the pen moves one glyph box
    /// (`PutText` 2B9408 -> 2B9850).
    pub dropped: Vec<u16>,
    /// Sprites `SetMsg` attached (`CMessageSprites +0x0C`, the glyphs that
    /// found a cell), which `ChangeQuestions` 324760 counts.
    pub sprites: u16,
}

impl Default for CampMsgText {
    fn default() -> Self {
        Self {
            slot: -1,
            shown: false,
            dropped: Vec::new(),
            sprites: 0,
        }
    }
}

impl CampMsgText {
    /// Whether the console drew this message at all.
    #[must_use]
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Whether the glyph at draw index `index` has a sprite.
    #[must_use]
    pub fn glyph_shown(&self, index: usize) -> bool {
        self.shown && u16::try_from(index).map_or(true, |index| !self.dropped.contains(&index))
    }

    /// The dropped draw indices as a set, for `layout_page_dropping` and
    /// `MessagePacket::simple_page_dropping`.
    #[must_use]
    pub fn dropped_set(&self) -> std::collections::BTreeSet<usize> {
        self.dropped
            .iter()
            .map(|index| usize::from(*index))
            .collect()
    }
}

/// A `CCampWindow`'s text: its four message ids and its message objects'
/// slots. Camp windows (`world::game_mode::CampText`) and the field's
/// camp-style windows can both hold one; the caller runs each window class's
/// `Update` against it in that class's order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampWindowText {
    /// `+0xA4..+0xB0`, -1 each (ctor USA321B40..321B48 fills them with 0xFF).
    pub ids: [i32; CAMP_WINDOW_IDS],
    pub messages: Vec<CampMsgText>,
    /// `+0xB8` bit 3: another live window of the manager has the same
    /// nonzero `GetSingleID` and this one waits (`Setup` 3214BC..321578
    /// sets it; `Run` 3209A0..320A34 clears it when no such window is left,
    /// then SetDispFlag(1) and Update, 320A38..320A88). GetMsgID answers -1
    /// while it is set (320F20..320F34).
    pub waiting: bool,
}

impl Default for CampWindowText {
    fn default() -> Self {
        Self::new(0)
    }
}

impl CampWindowText {
    #[must_use]
    pub fn new(objects: usize) -> Self {
        Self {
            ids: [-1; CAMP_WINDOW_IDS],
            messages: vec![CampMsgText::default(); objects],
            waiting: false,
        }
    }

    fn message_mut(&mut self, object: usize) -> &mut CampMsgText {
        if self.messages.len() <= object {
            self.messages.resize(object + 1, CampMsgText::default());
        }
        &mut self.messages[object]
    }

    #[must_use]
    pub fn message(&self, object: usize) -> CampMsgText {
        self.messages.get(object).cloned().unwrap_or_default()
    }

    /// `CCampWindow::GetMsgID` USA320F20: a waiting window (`+0xB8` bit 3)
    /// answers -1 (320F20..320F34); an index of 4 or more answers -1; an
    /// index already holding an id answers it (320F80..320F8C); otherwise
    /// the manager's first free id is stored and answered.
    pub fn get_msg_id(&mut self, ids: &mut CampMsgIds, index: usize) -> i32 {
        if self.waiting {
            return -1;
        }
        let Some(held) = self.ids.get_mut(index) else {
            return -1;
        };
        if *held != -1 {
            return *held;
        }
        *held = ids.take();
        *held
    }

    /// `CCampWindow::ClearMsgCache` USA320DA0, from every `Update`
    /// (320D80) and from `ClearObjects` (321894): per id other than -1,
    /// `ClearTextCache(id)` (320DD0), the id's bit freed, the id -1. The
    /// message slots stay.
    pub fn clear_msg_cache(&mut self, ids: &mut CampMsgIds, pool: &mut TextPool) {
        for held in &mut self.ids {
            if *held == -1 {
                continue;
            }
            pool.clear_text_cache(*held);
            ids.free(*held);
            *held = -1;
        }
    }

    /// `CCampMsgObject::ClearMsg` USA323310: `Clear(slot)` when the slot is
    /// not negative (323368), slot -1.
    pub fn clear_msg(&mut self, object: usize, pool: &mut TextPool) {
        let message = self.message_mut(object);
        if message.slot >= 0 {
            pool.clear(message.slot);
        }
        *message = CampMsgText::default();
    }

    /// `CMessageSprites::SetMsg(2, words, count)` USA2EA9A0 as the word
    /// setters reach it (SetCharaName 323C0C, SetItemMsg2 3242DC): ClearMsg
    /// first (323910 / 324134); the words up to the first 0, at most `limit`
    /// (16 for a name, 323A58..323A88; 21 for an item name, 324180..3241A4);
    /// none -> no message (323A90). Otherwise the template takes font page 1
    /// and the id's low byte (323AD4/323AE0, 3241E8/3241F4) and
    /// `TextOut(words, 0, count)` (2EAAF8) runs: speed 0, so every glyph looks
    /// up its cell at once (2B9BC8..2B9BEC). `words` is `None` when there is
    /// no record (323990..3239A4, 323A40): the object stays cleared.
    pub fn set_words_limited(
        &mut self,
        object: usize,
        id: i32,
        words: Option<&[u16]>,
        limit: usize,
        pool: &mut TextPool,
    ) {
        self.clear_msg(object, pool);
        let Some(words) = words else {
            return;
        };
        let count = words
            .iter()
            .take(limit)
            .take_while(|word| **word != 0)
            .count();
        if count == 0 {
            return;
        }
        let id = id as u8;
        let slot = pool.text_out(id);
        let message = self.message_mut(object);
        message.slot = slot;
        if slot < 0 {
            return;
        }
        message.shown = true;
        for (index, word) in words[..count].iter().enumerate() {
            if pool.put_glyph(id, glyph_key(*word, CAMP_FONT_PAGE)) == GlyphCell::Dropped {
                message.dropped.push(index as u16);
            } else {
                message.sprites = message.sprites.saturating_add(1);
            }
        }
    }

    /// `SetItemMsg2`'s message: unlike SetCharaName, a name with no words
    /// still makes a message (count 0), 3241B0..3242DC.
    fn set_item_words(&mut self, object: usize, id: i32, words: &[u16], pool: &mut TextPool) {
        self.clear_msg(object, pool);
        let count = words.iter().take(21).take_while(|word| **word != 0).count();
        let id = id as u8;
        let slot = pool.text_out(id);
        let message = self.message_mut(object);
        message.slot = slot;
        if slot < 0 {
            return;
        }
        message.shown = true;
        for (index, word) in words[..count].iter().enumerate() {
            if pool.put_glyph(id, glyph_key(*word, CAMP_FONT_PAGE)) == GlyphCell::Dropped {
                message.dropped.push(index as u16);
            } else {
                message.sprites = message.sprites.saturating_add(1);
            }
        }
    }

    /// SetCharaName's words (at most 16).
    pub fn set_words(
        &mut self,
        object: usize,
        id: i32,
        words: Option<&[u16]>,
        pool: &mut TextPool,
    ) {
        self.set_words_limited(object, id, words, 16, pool);
    }

    /// `CCampMsgObject::SetRmfMsg` USA324440: ClearMsg (324480), the template
    /// takes font page 1 and the id's low byte (3244C4, 3244D0), then
    /// `SetMsg(0, packet)` (3245B8) -> `CTalk::RmfStartSimple` (2EAABC):
    /// - the message file not loaded (`GetLoadStatus & 0x40`, 2EC004..
    ///   2EC010) -> -1 and no TextOut: `packet` is `None`;
    /// - `GetPacketAddress` null (2EC0B0) -> -1 and no TextOut: `packet` is
    ///   `Some(None)`;
    /// - else `TextOut(packet words, 0, count)` (2EC10C), speed 0: every
    ///   glyph of the stream looks up its cell at once, in stream order.
    pub fn set_packet(
        &mut self,
        object: usize,
        id: i32,
        packet: Option<Option<&[u8]>>,
        pool: &mut TextPool,
    ) {
        self.clear_msg(object, pool);
        let Some(Some(packet)) = packet else {
            return;
        };
        let id = id as u8;
        let slot = pool.text_out(id);
        let message = self.message_mut(object);
        message.slot = slot;
        if slot < 0 {
            return;
        }
        message.shown = true;
        let style = super::layout::PageStyle {
            font_page: CAMP_FONT_PAGE,
            ..super::layout::PageStyle::default()
        };
        if let Ok(parsed) = super::MessagePacket::parse(0, packet, style, CAMP_PACKET_TOKENS) {
            let page = parsed.simple_page_with_style([0, 0], style, &super::layout::FixedPitch);
            message.dropped = pool
                .page_glyph_cells(id, &page)
                .into_iter()
                .map(|index| index as u16)
                .collect();
            let glyphs = page
                .lines
                .iter()
                .flat_map(|line| line.glyphs.iter())
                .filter(|placed| placed.kind == super::layout::DrawKind::Glyph)
                .count();
            message.sprites =
                u16::try_from(glyphs.saturating_sub(message.dropped.len())).unwrap_or(u16::MAX);
        }
    }

    /// The window going: `~CCampWindow` USA3219A0 -> `ClearObjects` 321880
    /// (ClearMsgCache first, 321894), then each object's destructor
    /// (321920): `~CCampMsgObject` 326E30 -> ClearMsg (326E58).
    pub fn release(&mut self, ids: &mut CampMsgIds, pool: &mut TextPool) {
        self.clear_msg_cache(ids, pool);
        for object in 0..self.messages.len() {
            self.clear_msg(object, pool);
        }
    }

    /// Run one `Update` (USA320D80's ClearMsgCache, then the class's
    /// `GetMsgID` / setter calls in order).
    pub fn update(
        &mut self,
        ops: &[CampMsgOp],
        sources: &CampTextSources,
        ids: &mut CampMsgIds,
        pool: &mut TextPool,
    ) {
        self.clear_msg_cache(ids, pool);
        self.run_steps(ops, sources, ids, pool);
    }

    /// A class's `GetMsgID` / setter calls outside `Update` (a per-row Draw
    /// a scroll calls, `CCampItemScrollWindow` USA31D740..31D758 ->
    /// `DrawScrlItem`): no ClearMsgCache, held ids answer themselves.
    pub fn run_steps(
        &mut self,
        ops: &[CampMsgOp],
        sources: &CampTextSources,
        ids: &mut CampMsgIds,
        pool: &mut TextPool,
    ) {
        for op in ops {
            match op {
                CampMsgOp::Id { index } => {
                    self.get_msg_id(ids, usize::from(*index));
                }
                CampMsgOp::Words {
                    object,
                    index,
                    words,
                    limit,
                } => {
                    let id = self.get_msg_id(ids, usize::from(*index));
                    self.set_words_limited(
                        usize::from(*object),
                        id,
                        words.as_deref(),
                        usize::from(*limit),
                        pool,
                    );
                }
                CampMsgOp::Packet {
                    object,
                    index,
                    source,
                    packet,
                } => {
                    let id = self.get_msg_id(ids, usize::from(*index));
                    let source = match source {
                        CampTextSource::Technique { .. } if !sources.files.contains_key(source) => {
                            sources.last_technique.unwrap_or(*source)
                        }
                        other => *other,
                    };
                    let packet = sources.packet(source, *packet);
                    self.set_packet(usize::from(*object), id, packet, pool);
                }
                CampMsgOp::Clear { object } => self.clear_msg(usize::from(*object), pool),
                CampMsgOp::Questions { object, index } => {
                    // ChangeQuestions 324760: no sprite array -> return
                    // (32478C); else min(sprites, 20) question marks
                    // (3247A4..3247AC, string 3515A0) through SetSJISMsg
                    // 324DA0 (ClearMsg, font page 1, the id, SetMsg(1) ->
                    // TextOutforSJIS 2B9E30).
                    let id = self.get_msg_id(ids, usize::from(*index));
                    let object = usize::from(*object);
                    let count = self.message(object).sprites.min(20);
                    if count == 0 {
                        continue;
                    }
                    self.clear_msg(object, pool);
                    let tokens: Vec<SjisToken> = (0..count)
                        .map(|_| sources.question.map_or(SjisToken::Space, SjisToken::Glyph))
                        .collect();
                    let (slot, dropped) = pool.text_out_sjis(id as u8, CAMP_FONT_PAGE, &tokens);
                    let message = self.message_mut(object);
                    message.slot = slot;
                    if slot >= 0 {
                        message.shown = true;
                        message.sprites = count.saturating_sub(dropped.len() as u16);
                        message.dropped = dropped;
                    }
                }
                CampMsgOp::Sjis {
                    object,
                    index,
                    tokens,
                } => {
                    let id = self.get_msg_id(ids, usize::from(*index));
                    self.set_sjis(usize::from(*object), id, tokens, pool);
                }
                CampMsgOp::ItemName {
                    object,
                    index,
                    item,
                } => {
                    let id = self.get_msg_id(ids, usize::from(*index));
                    let object = usize::from(*object);
                    if *item == 0 {
                        self.clear_msg(object, pool);
                        continue;
                    }
                    let words = sources.item_names.get(item).map(Vec::as_slice);
                    self.set_item_words(object, id, words.unwrap_or(&[]), pool);
                }
            }
        }
    }
}

impl CampWindowText {
    /// `CCampMsgObject::SetSJISMsg` USA324DA0: ClearMsg (324DD8), then
    /// `SetMsg(1, text)` (324F0C) -> `TextOutforSJIS` 2B9E30 under the id's
    /// low byte with font page 1 (324E18, 324E24): a slot or -1, and every
    /// glyph's cell at once (speed 0).
    pub fn set_sjis(&mut self, object: usize, id: i32, tokens: &[SjisToken], pool: &mut TextPool) {
        self.clear_msg(object, pool);
        let (slot, dropped) = pool.text_out_sjis(id as u8, CAMP_FONT_PAGE, tokens);
        let message = self.message_mut(object);
        message.slot = slot;
        if slot < 0 {
            return;
        }
        let drawn = tokens
            .iter()
            .filter(|token| matches!(token, SjisToken::Glyph(_)))
            .count();
        message.shown = true;
        message.sprites = (drawn.saturating_sub(dropped.len())).min(usize::from(u16::MAX)) as u16;
        message.dropped = dropped;
    }
}

/// Token bound for a Camp packet (the same order as the app's laying).
pub const CAMP_PACKET_TOKENS: usize = 16_384;

/// One stream word `CTextMessage::ConvetStringFromSJIS` USA2B9C30 writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SjisToken {
    /// A glyph word: the SJIS code's index in the font's half table,
    /// `(index / 0xF0) << 8 | (index % 0xF0 + 0x10) | half << 14`
    /// (2B9CE4..2B9D2C).
    Glyph(u16),
    /// `WriteCommand(1)` 2B9D80: the full-width space 0x8140, or a two-byte
    /// code found in neither half table (2B9D68 -> 2B9D78).
    Space,
    /// `WriteCommand(0x0A)` 2B9DC0: a `\n` followed by another `\n` (both
    /// consumed, 2B9DA0..2B9DCC). Any other single byte writes nothing.
    Newline,
}

/// `CTextMessage::ConvetStringFromSJIS` USA2B9C30: per byte, `>= 0x81`
/// takes the next byte as the high half of a code (2B9C88..2B9CA8); 0x8140
/// is a space; else the font's two SJIS tables (`+0xA58`/`+0xA5C`, counts
/// `+0xA60`/`+0xA64`) are searched in order (2B9CB8..2B9D58) — `lookup`
/// is that search (`Font::glyph_for_shift_jis`). A byte below 0x81 writes
/// only the `\n\n` newline. The end record (2B9DE0) is implied.
#[must_use]
pub fn convert_sjis(bytes: &[u8], lookup: impl Fn(u16) -> Option<u16>) -> Vec<SjisToken> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(&byte) = bytes.get(at) {
        if byte == 0 {
            break;
        }
        at += 1;
        if byte >= 0x81 {
            let high = bytes.get(at).copied().unwrap_or(0);
            at += 1;
            let code = u16::from(byte) | (u16::from(high) << 8);
            match (code != 0x4081).then(|| lookup(code)).flatten() {
                Some(word) => out.push(SjisToken::Glyph(word)),
                None => out.push(SjisToken::Space),
            }
        } else if byte == 0x0A && bytes.get(at) == Some(&0x0A) {
            at += 1;
            out.push(SjisToken::Newline);
        }
    }
    out
}

impl TextPool {
    /// `CTextMessage::TextOutforSJIS` USA2B9E30: the converted words go to
    /// `TextOut(words, 0, glyph count)` (2B9E8C): a slot or -1, and with
    /// speed 0 every glyph looks up its cell at once (2B9BC8..2B9BEC).
    /// Answers the slot and the draw indices (glyphs and spaces, in order)
    /// of the glyphs that found no cell.
    pub fn text_out_sjis(
        &mut self,
        id: u8,
        font_page: u8,
        tokens: &[SjisToken],
    ) -> (i32, Vec<u16>) {
        let slot = self.text_out(id);
        let mut dropped = Vec::new();
        if slot < 0 {
            return (slot, dropped);
        }
        let mut draw = 0u16;
        for token in tokens {
            match token {
                SjisToken::Glyph(word) => {
                    if self.put_glyph(id, glyph_key(*word, font_page)) == GlyphCell::Dropped {
                        dropped.push(draw);
                    }
                    draw = draw.wrapping_add(1);
                }
                SjisToken::Space => draw = draw.wrapping_add(1),
                SjisToken::Newline => {}
            }
        }
        (slot, dropped)
    }
}

/// A Camp message file the `CCampMsgObject` setters read through the
/// `ICampInformation` getters (`CRadiCampBasic` vtable 164020: +0x34
/// GetCampMsg, +0x38 GetItemMsg, +0x40 GetTecMsg, +0x44 GetTacticsNameMsg,
/// +0x54 GetSkillNameMsg, +0x58 GetSkillSimpleInfoMsg, +0x5C GetLinkNameMsg,
/// +0x60 GetLinkDetailInfoMsg, +0x6C GetItemDInfoMsg).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum CampTextSource {
    /// Message data file `n` (disc 5's message index): the Camp message is 5,
    /// a book is 10 + book.
    MessageData(u16),
    /// OtherData container `container` (disc 206), RMF member `member`.
    OtherData { container: u16, member: u16 },
    /// The map camp's point names (`CRadiCampMapBasic::GetMapPointNameMsg`
    /// 3F58B0: region 0/1/2 -> warp OtherData members 2/4/6), as the port's
    /// warp region holds them (`WarpRegion::name_rmf`).
    MapPointNames(u8),
    /// A field map's own name RMF (map archive attachment 6), which
    /// `CRadiMapDispBase::DrawMapName` 4163F0 attaches to the talk's slot 1.
    MapNames(u32),
    /// A character's technique message (`CRadiCampBasic::GetTecMsg`
    /// 4144D0, the technique data `SetupTecData` 31BC90 selected): packet
    /// `2 * id` the name, `2 * id + 1` the description.
    Technique {
        character: u16,
        style: u8,
        weapon: u8,
    },
    /// The training window's message file (`ICampInformation::
    /// GetTrainingMsg`, vtable +0x50, read by `SetTrainingMenuMsg` USA323790
    /// and `SetTrainingCommentMsg` 323700): the event RMF window 17 attached,
    /// which the engine already holds (`WindowRuntime::
    /// session_training_packets`); providers never load it.
    TrainingEvent,
}

/// One message file's packets as `GetPacketAddress` finds them: `None` for a
/// packet the file's table has no address for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CampPackets {
    pub packets: Vec<Option<std::sync::Arc<[u8]>>>,
}

/// The Camp message files the port has loaded (the console's loaded
/// `CFileObject`s): a source absent here is not loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CampTextSources {
    pub files: std::collections::BTreeMap<CampTextSource, std::sync::Arc<CampPackets>>,
    /// Item names (`GetCharaParameterData(6)` rows) read so far.
    pub item_names: std::collections::BTreeMap<u16, Vec<u16>>,
    /// The font's glyph word for the SJIS `？` (0x8148), for ChangeQuestions.
    pub question: Option<u16>,
    /// The technique message last attached: `GetTecMsg` 4144D0 re-attaches
    /// a party member's technique data only when its slot (`+0xAC`) is not
    /// null (414500..414528) and answers the OtherData object whatever it
    /// holds, so a member with no technique data reads the last one.
    pub last_technique: Option<CampTextSource>,
    /// Files the provider was asked for and could not give: these are the
    /// console's "not loaded" files. A file never asked for is only one the
    /// port has not read yet.
    pub attempted: std::collections::BTreeSet<CampTextSource>,
    /// Item names asked for and not found.
    pub item_attempted: std::collections::BTreeSet<u16>,
    /// The sources were prepared at least once (the `？` word is settled).
    pub prepared: bool,
}

impl CampTextSources {
    /// Whether every source these steps read has been loaded or asked for.
    /// The console loads a Camp's message data before its windows run
    /// (`CCampWindowManager::CheckAndLoadMsgData`); the port reads them
    /// between Runs, so a window whose sources were not yet asked for waits
    /// with its Update instead of making its messages from files that only
    /// look "not loaded".
    #[must_use]
    pub fn ready(&self, ops: &[CampMsgOp]) -> bool {
        ops.iter().all(|op| match op {
            CampMsgOp::Packet { source, .. } => {
                matches!(source, CampTextSource::TrainingEvent)
                    || self.files.contains_key(source)
                    || self.attempted.contains(source)
            }
            CampMsgOp::ItemName { item, .. } => {
                *item == 0
                    || self.item_names.contains_key(item)
                    || self.item_attempted.contains(item)
            }
            CampMsgOp::Questions { .. } => self.prepared,
            CampMsgOp::Id { .. }
            | CampMsgOp::Words { .. }
            | CampMsgOp::Clear { .. }
            | CampMsgOp::Sjis { .. } => true,
        })
    }

    /// `None`: the file is not loaded; `Some(None)`: no such packet.
    #[must_use]
    pub fn packet(&self, source: CampTextSource, packet: u16) -> Option<Option<&[u8]>> {
        let file = self.files.get(&source)?;
        Some(
            file.packets
                .get(usize::from(packet))
                .and_then(|packet| packet.as_deref())
                .filter(|packet| !packet.is_empty()),
        )
    }
}

/// One step of a window class's `Update`, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CampMsgOp {
    /// `GetMsgID(index)` whose answer no setter uses (the id is held).
    Id { index: u8 },
    /// `GetMsgID(index)` then a word setter (`SetCharaName`, `SetItemMsg2`).
    Words {
        object: u8,
        index: u8,
        words: Option<Vec<u16>>,
        limit: u8,
    },
    /// `GetMsgID(index)` then `SetRmfMsg` (directly or through `SetCampMsg`,
    /// `SetTecMsg`, `SetSkillNameMsg`, ...).
    Packet {
        object: u8,
        index: u8,
        source: CampTextSource,
        packet: u16,
    },
    /// `ClearMsg` (a setter's out-of-range branch).
    Clear { object: u8 },
    /// `GetMsgID(index)` then `ChangeQuestions(id)` on `object`.
    Questions { object: u8, index: u8 },
    /// `GetMsgID(index)` then `SetItemMsg2` USA3240F0: item 0 -> ClearMsg
    /// (324120); else the item's name words (`GetCharaParameterData(6)` row
    /// `item * 0x2A`, up to the first 0, at most 21, 324180..3241A4) through
    /// `SetMsg(2)` (3242DC). A name the port has not read makes a message
    /// with no glyphs, as an absent table does (324158 -> 3241B0).
    ItemName { object: u8, index: u8, item: u16 },
    /// `GetMsgID(index)` then `CCampMsgObject::SetSJISMsg` USA324DA0 (also
    /// reached from `SetNumberMsg` 3245F0 after `NumberToWideText`):
    /// ClearMsg (324DD8), font page 1 and the id's low byte in the template
    /// (324E18, 324E24), `SetMsg(1)` 324F0C -> `TextOutforSJIS` 2B9E30 on the
    /// converted tokens.
    Sjis {
        object: u8,
        index: u8,
        tokens: Vec<SjisToken>,
    },
}

#[cfg(test)]
#[path = "../../tests/unit/message/text_pool_camp_tests.rs"]
mod camp_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/text_pool_tests.rs"]
mod tests;
