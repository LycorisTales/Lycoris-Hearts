//! The text system's two pools, shared by every text the game draws: 255
//! message slots (slot 0 is the template) and 192 glyph cells.
//!
//! Text is drawn from laid pages; this module only keeps the pools'
//! accounting so a text user can tell when a message would be dropped (no
//! slot: writing it answers -1) or a glyph (no cell: its sprite is skipped).

/// Slots 1..0xFF are usable; 0x100 or more is no slot.
pub const SLOT_LIMIT: usize = 0x100;

/// The number of glyph cells.
pub const CELL_COUNT: usize = 0xC0;

/// Each cell carries up to five message ids.
pub const CELL_IDS: usize = 5;

/// An unused cell (a fresh pool fills the array with 0xFF).
pub const CELL_FREE: u64 = u64::MAX;

/// Bit 23: the cell lost its last id and goes at the next
/// [`TextPool::refresh_cache`].
pub const CELL_STALE: u64 = 0x0080_0000;

/// The glyph search compares the low 23 bits with the glyph key.
pub const CELL_KEY_MASK: u64 = 0x007F_FFFF;

/// An id whose byte is all ones is an empty id position.
const ID_EMPTY: u64 = 0xFF;

/// The id every talk message carries: the talk's default text setup stores 1
/// in the template's id, sentences and balloon messages copy the running
/// message's, and every talk release (sentence, end, wipe, balloon release)
/// clears id 1.
pub const TALK_TEXT_ID: u8 = 1;

/// The id of the message box's two messages (the question and the options):
/// the box stores 0x16 in the template's id before starting each, and its
/// deletion clears that id from the slots and the cache.
pub const MESSAGE_BOX_TEXT_ID: u8 = 0x16;

/// The id of event command 0x8F's text: 0xFA in the template's id; sub-mode
/// 7 clears it from the slots and the cache.
pub const DEBUG_TEXT_ID: u8 = 0xFA;

/// One release a text user makes on the pool that cannot be applied at once
/// (from a window's run): applied in order before the frame's cache refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextPoolOp {
    /// [`TextPool::clear`].
    Clear(i32),
    /// [`TextPool::clear_by_id`].
    ClearById(i32),
    /// [`TextPool::clear_text_cache`].
    ClearTextCache(i32),
}

/// What [`TextPool::name_plate_text`] left a name plate with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NamePlateText {
    /// The message's slot; 0 for none.
    pub slot: i32,
    /// Glyph index bits with no cell (all bits: no message at all).
    pub dropped: u32,
    /// The plate's text setter ended in a clear: the plate is hidden.
    pub cleared: bool,
}

/// What the glyph search did with one glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GlyphCell {
    /// A cell already held the glyph for this id or had a free id position.
    Cached(usize),
    /// The first free cell took the glyph and the upload count grew by one.
    Uploaded(usize),
    /// Neither: no sprite, the pen moves one glyph box and the budget is spent.
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TextPool {
    /// The id of each live message; index 0 is the template and never live.
    slots: Vec<Option<u8>>,
    /// The glyph cells: the key in the low 23 bits, the stale bit 23, and
    /// five id bytes from bit 24.
    cells: Vec<u64>,
    /// Cells uploaded since the last cache refresh, which resets it to the
    /// number of cells still held.
    uploads: u16,
}

impl Default for TextPool {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPool {
    /// A fresh pool: every slot cleared, every cell free, no uploads.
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

    /// Takes a slot: `n > 0` takes slot `n` whatever it holds; otherwise the
    /// first empty slot of 1..0xFF. No slot answers -1. The new message is a
    /// copy of the template, so it carries the template's id.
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

    /// The slot half of writing a message: `get_slot(0)`; a negative answer
    /// is returned as -1 and nothing is created.
    pub fn text_out(&mut self, id: u8) -> i32 {
        self.get_slot(0, id)
    }

    /// Clears slots: 0x100 or more does nothing; `n <= 0` frees slots
    /// 1..0xFF, otherwise slot `n`. The glyph writer's own release of the
    /// message it runs (result 0x800 with low byte 2) is the same as `n > 0`.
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

    /// Frees every live slot of 1..0xFF whose id is `id`, or every live slot
    /// for a negative id.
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

    /// Releases `id` from the glyph cells. A negative id or 0xFF and above
    /// writes `0x0080_0000` to every cell: stale, key 0, ids all 0. Otherwise,
    /// per cell, the first id position holding `id` becomes 0xFF and a cell
    /// whose five positions are all 0xFF is marked stale.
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

    /// The cache refresh, the last text work of each frame: a stale cell
    /// becomes free and the upload count becomes the number of cells still
    /// held.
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

    /// The cell search for one glyph, and its outcome.
    pub fn put_glyph(&mut self, id: u8, key: u32) -> GlyphCell {
        self.fix_shape();
        let key = u64::from(key);
        let mut free: Option<usize> = None;
        let mut found: Option<(usize, usize)> = None;
        'cells: for (index, &cell) in self.cells.iter().enumerate() {
            // The first all-ones cell is remembered and not compared; a later
            // one is compared like any other cell.
            if free.is_none() && cell == CELL_FREE {
                free = Some(index);
                continue;
            }
            if cell & CELL_KEY_MASK != key {
                continue;
            }
            // The five id bytes from bit 24 up; the first that is this
            // message's id or 0xFF.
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
            // Clear bit 23 and store the id.
            let shift = 24 + 8 * position;
            let cell = &mut self.cells[index];
            *cell &= !CELL_STALE;
            *cell = (*cell & !(0xFF << shift)) | (u64::from(id) << shift);
            return GlyphCell::Cached(index);
        }
        let Some(index) = free else {
            return GlyphCell::Dropped;
        };
        // Ids 4..1 all ones, id 0 = this id, the key below.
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

    /// The glyph writer run to the end of a message written with speed 0:
    /// such a message is laid at once and does not stop on the budget, so
    /// every glyph looks for its cell now, in stream order. `page` is the
    /// message laid with no glyph dropped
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

    /// A name plate's text on the pool, for a plate created with `id`:
    /// - id 0: nothing is set.
    /// - simple: the packet message starts with template id `id`; -1 ->
    ///   `clear`. Resolved packets share glyph cells with all other messages.
    /// - character name: character 0 returns; no name words -> `clear`; else
    ///   the words are written with speed 0 and every glyph is looked up at
    ///   once (font page 1); a -1 slot makes no sprites.
    /// - when sprites were made, an anonymous plate drops its id (from the
    ///   slots and the cache) and shows three `？`.
    ///
    /// `name` is `None` when the engine does not hold the words (the slot is
    /// still taken). `question` is the font's glyph word for `？`.
    pub fn name_plate_text(
        &mut self,
        id: u8,
        param: &super::window::NameDispParam,
        question: Option<u16>,
    ) -> NamePlateText {
        self.name_plate_page(id, param, question, None)
    }

    pub fn name_plate_page(
        &mut self,
        id: u8,
        param: &super::window::NameDispParam,
        question: Option<u16>,
        page: Option<&super::layout::LaidPage>,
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
            made_sprites = if let Some(page) = page {
                let mut count = 0;
                for glyph in page.lines.iter().flat_map(|line| &line.glyphs) {
                    if glyph.kind != super::layout::DrawKind::Glyph {
                        continue;
                    }
                    if self.put_glyph(id, glyph_key(glyph.word, glyph.font_page))
                        == GlyphCell::Dropped
                    {
                        if glyph.draw_index < 32 {
                            answer.dropped |= 1 << glyph.draw_index;
                        }
                    } else {
                        count += 1;
                    }
                }
                // The primitive clears itself if its entire sprite array fills.
                if count >= 32 {
                    answer.cleared = true;
                    return answer;
                }
                count != 0
            } else {
                self.clear(slot);
                return NamePlateText {
                    cleared: true,
                    ..Default::default()
                };
            };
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
    /// cell's two halves, then the upload count.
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

    /// Cells uploaded since the last cache refresh.
    #[must_use]
    pub fn uploads(&self) -> u16 {
        self.uploads
    }
}

/// A glyph's cell key: the glyph word's low byte less 0x10, plus 0xF0 per
/// step of the high byte's low six bits, the high byte's top two bits at
/// bits 14..15 and the message's font page from bit 16.
#[must_use]
pub fn glyph_key(word: u16, font_page: u8) -> u32 {
    let [low, high] = word.to_le_bytes();
    let code = u32::from(low)
        .wrapping_sub(0x10)
        .wrapping_add(u32::from(high & 0x3F) * 0xF0);
    code | (u32::from(high & 0xC0) << 8) | (u32::from(font_page) << 16)
}

/// The font page every camp message setter writes into the template before
/// making its message.
pub const CAMP_FONT_PAGE: u8 = 1;

/// A camp window's message ids (an index of 4 or more answers -1).
pub const CAMP_WINDOW_IDS: usize = 4;

/// The message-id bitmap a camp window manager holds. Every camp window added
/// to the manager takes its message ids here.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampMsgIds {
    /// Set up; id lookups answer -1 without it.
    pub enabled: bool,
    /// Ids the bitmap holds.
    pub count: i32,
    /// The id of bit 0.
    pub base: i32,
    /// One bit per id, set while a window holds it.
    bits: Vec<u64>,
}

impl CampMsgIds {
    /// The camp's loading state: any old bits go, then 0x1B ids in one 64-bit
    /// word, all clear, first id 1, set up.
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

    /// The id search: the first clear bit of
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

    /// Releases one id: only with the bitmap set up and a non-negative id.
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

/// One camp message object's message and its slot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampMsgText {
    /// The slot the message took; -1 for none (as created).
    pub slot: i32,
    /// A message was made: writing it answered a slot. Without one no
    /// sprites are attached and nothing is drawn.
    pub shown: bool,
    /// Draw indices (glyphs and `01` spaces, in stream order) of the glyphs
    /// that found no cell: no sprite, the pen moves one glyph box.
    pub dropped: Vec<u16>,
    /// Sprites attached (the glyphs that found a cell), which the
    /// question-mark replacement counts.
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
    /// Whether this message is drawn at all.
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

/// A camp window's text: its four message ids and its message objects'
/// slots. Camp windows (`world::game_mode::CampText`) and the field's
/// camp-style windows can both hold one; the caller runs each window class's
/// update against it in that class's order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampWindowText {
    /// The four message ids, -1 each when created.
    pub ids: [i32; CAMP_WINDOW_IDS],
    pub messages: Vec<CampMsgText>,
    /// Another live window of the manager has the same nonzero single id and
    /// this one waits: set at setup, cleared by the window's run when no such
    /// window is left (which then shows and updates the window). Id lookups
    /// answer -1 while it is set.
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

    /// A message id: a waiting window answers -1; an index of 4 or more
    /// answers -1; an index already holding an id answers it; otherwise the
    /// manager's first free id is stored and answered.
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

    /// Run by every update and when the window's objects are cleared: per id
    /// other than -1, the id leaves the glyph cache, its bit is freed and the
    /// id becomes -1. The message slots stay.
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

    /// Clears the object's slot when it is not negative, then sets it to -1.
    pub fn clear_msg(&mut self, object: usize, pool: &mut TextPool) {
        let message = self.message_mut(object);
        if message.slot >= 0 {
            pool.clear(message.slot);
        }
        *message = CampMsgText::default();
    }

    /// A message from glyph words, as the name setters make it:
    /// [`Self::clear_msg`] first; the words up to the first 0, at most `limit`
    /// (16 for a name, 21 for an item name); none -> no message. Otherwise the
    /// template takes font page 1 and the id's low byte and the words are
    /// written with speed 0, so every glyph looks up its cell at once.
    /// `words` is `None` when there is no record: the object stays cleared.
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

    /// An item name's message: unlike a character name, a name with no words
    /// still makes a message (count 0).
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

    /// A character name's words (at most 16).
    pub fn set_words(
        &mut self,
        object: usize,
        id: i32,
        words: Option<&[u16]>,
        pool: &mut TextPool,
    ) {
        self.set_words_limited(object, id, words, 16, pool);
    }

    /// A message from an RMF packet: [`Self::clear_msg`], the template takes
    /// font page 1 and the id's low byte, then the packet starts:
    /// - the message file not loaded -> -1 and no message: `packet` is `None`;
    /// - no such packet -> -1 and no message: `packet` is `Some(None)`;
    /// - else the packet words are written with speed 0: every glyph of the
    ///   stream looks up its cell at once, in stream order.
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

    /// The window going: [`Self::clear_msg_cache`] first, then each object's
    /// [`Self::clear_msg`].
    pub fn release(&mut self, ids: &mut CampMsgIds, pool: &mut TextPool) {
        self.clear_msg_cache(ids, pool);
        for object in 0..self.messages.len() {
            self.clear_msg(object, pool);
        }
    }

    /// Run one update: [`Self::clear_msg_cache`], then the class's id lookups
    /// and setter calls in order.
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

    /// A class's id lookups and setter calls outside an update (a scroll's
    /// per-row draw): no cache clear, held ids answer themselves.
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
                    // Question marks: no sprite array -> return; else
                    // min(sprites, 20) question marks through
                    // [`Self::set_sjis`].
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
    /// A message from Shift-JIS text: [`Self::clear_msg`], then the text is
    /// written under the id's low byte with font page 1: a slot or -1, and
    /// every glyph's cell at once (speed 0).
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

/// One stream word the Shift-JIS conversion writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SjisToken {
    /// A glyph word: the SJIS code's index in the font's half table,
    /// `(index / 0xF0) << 8 | (index % 0xF0 + 0x10) | half << 14`.
    Glyph(u16),
    /// Command 1: the full-width space 0x8140, or a two-byte code found in
    /// neither half table.
    Space,
    /// Command 0x0A: a `\n` followed by another `\n` (both consumed). Any
    /// other single byte writes nothing.
    Newline,
}

/// Converts Shift-JIS text: per byte, `>= 0x81` takes the next byte as the
/// high half of a code; 0x8140 is a space; else the font's two SJIS tables
/// are searched in order — `lookup` is that search
/// (`Font::glyph_for_shift_jis`). A byte below 0x81 writes only the `\n\n`
/// newline. The end record is implied.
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
    /// Writes converted Shift-JIS words with speed 0: a slot or -1, and every
    /// glyph looks up its cell at once.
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

/// A camp message file the camp message setters read: camp, item, technique,
/// tactics name, skill name and info, link name and detail, and item detail
/// messages.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum CampTextSource {
    /// Message data file `n` (disc 5's message index): the Camp message is 5,
    /// a book is 10 + book.
    MessageData(u16),
    /// OtherData container `container` (disc 206), RMF member `member`.
    OtherData { container: u16, member: u16 },
    /// The map camp's point names (region 0/1/2 -> warp OtherData members
    /// 2/4/6), as the warp region holds them (`WarpRegion::name_rmf`).
    MapPointNames(u8),
    /// A field map's own name RMF (map archive attachment 6), which the map
    /// name display attaches to the talk's slot 1.
    MapNames(u32),
    /// A character's technique message (from the selected technique data):
    /// packet `2 * id` the name, `2 * id + 1` the description.
    Technique {
        character: u16,
        style: u8,
        weapon: u8,
    },
    /// The training window's message file (its menu and comment messages):
    /// the event RMF window 17 attached, which the engine already holds
    /// (`WindowRuntime::session_training_packets`); providers never load it.
    TrainingEvent,
}

/// One message file's packets as the packet lookup finds them: `None` for a
/// packet the file's table has no address for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CampPackets {
    pub packets: Vec<Option<std::sync::Arc<[u8]>>>,
}

/// The camp message files loaded so far: a source absent here is not loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CampTextSources {
    pub files: std::collections::BTreeMap<CampTextSource, std::sync::Arc<CampPackets>>,
    /// Item names (parameter table 6 rows) read so far.
    pub item_names: std::collections::BTreeMap<u16, Vec<u16>>,
    /// The font's glyph word for the SJIS `？` (0x8148), for question marks.
    pub question: Option<u16>,
    /// The technique message last attached: a party member's technique data
    /// is re-attached only when its slot is not empty, and the shared
    /// OtherData object is answered whatever it holds, so a member with no
    /// technique data reads the last one.
    pub last_technique: Option<CampTextSource>,
    /// Files the provider was asked for and could not give: these are the
    /// "not loaded" files. A file never asked for is only one not read yet.
    pub attempted: std::collections::BTreeSet<CampTextSource>,
    /// Item names asked for and not found.
    pub item_attempted: std::collections::BTreeSet<u16>,
    /// The sources were prepared at least once (the `？` word is settled).
    pub prepared: bool,
}

impl CampTextSources {
    /// Whether every source these steps read has been loaded or asked for.
    /// A camp's message data is loaded before its windows run; here it is
    /// read between runs, so a window whose sources were not yet asked for
    /// waits with its update instead of making its messages from files that
    /// only look "not loaded".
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

/// One step of a window class's update, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CampMsgOp {
    /// An id lookup at `index` whose answer no setter uses (the id is held).
    Id { index: u8 },
    /// An id lookup then a word setter (a character or item name).
    Words {
        object: u8,
        index: u8,
        words: Option<Vec<u16>>,
        limit: u8,
    },
    /// An id lookup then an RMF packet message (camp, technique, skill name,
    /// ...).
    Packet {
        object: u8,
        index: u8,
        source: CampTextSource,
        packet: u16,
    },
    /// Clears the object's message (a setter's out-of-range branch).
    Clear { object: u8 },
    /// An id lookup then question marks on `object`.
    Questions { object: u8, index: u8 },
    /// An id lookup then an item name: item 0 clears the message; else the
    /// item's name words (parameter table 6 row `item * 0x2A`, up to the
    /// first 0, at most 21) make the message. A name not read yet makes a
    /// message with no glyphs, as an absent table does.
    ItemName { object: u8, index: u8, item: u16 },
    /// An id lookup then a Shift-JIS message (also used for numbers turned
    /// into wide text): the message is cleared, the template takes font page
    /// 1 and the id's low byte, and the converted tokens are written.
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
