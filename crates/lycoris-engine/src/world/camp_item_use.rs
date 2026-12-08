//! Ordinary field Camp item Use. Recovery and removal have different owners
//! (the effect, the action window, the list); no draw or host timer commits either.
use super::{
    World,
    camp_cursor_layout::{CampCursorLayout, CursorObject, cursor_paf_heap_bytes},
    camp_paf_window::CampPafWindow,
    camp_presentation::CampPartyCard,
    game_mode::{CampCursorPoint, CampItemsFocus, CampSound},
    special_effects::SpecialEffectCollection,
};
use crate::{
    actors::ActorId,
    combat::action::ItemUse,
    flags::EventFlags,
    game_state::PersistentGameState,
    inventory::{ItemInfo, PersonalInventory},
    personal::PersonalStore,
    rng::EngineRandom,
};
use lycoris_core::digest::Digest;
use lycoris_formats::{item_parameters::ItemParameters, paf::Paf};
use std::{io, sync::Arc};

pub const CAMP_USE_CAPACITY: usize = 4;

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}
fn source_digest(bytes: &[u8]) -> [u8; 32] {
    let mut hash = Digest::new();
    hash.update(bytes);
    hash.finish()
}

/// Bounds the effect clock; both effect PAFs end well before it.
const FX_CLOCK_LIMIT: f32 = 1.0e6;

/// Feedback bits the use effect reads from a card: 0x10/0x20 play the effect
/// on object 22, byte 1's 0x04 on object 6.
pub const FEEDBACK_HP: u16 = 0x10;
pub const FEEDBACK_MAX_HP: u16 = 0x20;
pub const FEEDBACK_CURE: u16 = 0x400;

/// Item words whose field special-effect writer is owned here. Word 0 is
/// skipped by item consumption; low 0 dispatches to a handler that returns
/// before any write or abort tail.
fn field_effect_owned(word: u16) -> bool {
    word == 0
        || (word >> 12 == 9
            && matches!(
                word & 0xfff,
                0 | 0x0a..=0x13 | 0x16 | 0x17 | 0x2c | 0x2e..=0x31 | 0x33 | 0x34 | 0x5c
            ))
}

fn stat16(prefix: &[u8; 0x84], offset: usize) -> i32 {
    i32::from(i16::from_le_bytes([prefix[offset], prefix[offset + 1]]))
}

/// The stat-growth rows, after the signed +14/+18/+1C/+20 halfwords and the
/// cap/base words are patched in.
fn grow_rows(prefix: &[u8; 0x84]) -> [(u16, i32, i32); 5] {
    let life = CampUseLife::from_prefix(prefix);
    [
        (0x2c, 999, stat16(prefix, 0x14)),
        (0x2e, 999, stat16(prefix, 0x18)),
        (0x2f, 999, stat16(prefix, 0x1c)),
        (0x30, 999, stat16(prefix, 0x20)),
        (0x31, life.cap, life.base),
    ]
}

/// The item-used check, field branch (flag 220 clear). `current` is the
/// current character's life; either record absent refuses.
pub fn field_item_used(
    target: Option<&[u8; 0x84]>,
    current: Option<&[u8; 0x84]>,
    effect: u16,
) -> bool {
    let (Some(target), Some(current)) = (target, current) else {
        return false;
    };
    let life = CampUseLife::from_prefix(target);
    let effect = effect & 0xfff;
    if life.state == 10 {
        return effect == 0x7c;
    }
    if effect == 0x7c {
        return false;
    }
    let full = life.hp == life.ceiling();
    if !full && matches!(effect, 0x16 | 0x17) {
        return true;
    }
    // The current character's life byte 0x24 is the Volty gauge.
    if effect == 0x5c && !(full && current[0x24] == 100) {
        return true;
    }
    // Ailments 1..9 pair with cures 0x0A..0x12; 0x13 cures any ailment.
    if (1..=9).contains(&life.state) && u16::from(life.state) + 9 == effect {
        return true;
    }
    if life.state != 0 && effect == 0x13 {
        return true;
    }
    let grow = grow_rows(target);
    if let Some(&(_, limit, value)) = grow.iter().find(|row| row.0 == effect) {
        return limit != value;
    }
    matches!(effect, 0x33 | 0x34)
        && grow
            .iter()
            .any(|&(id, limit, value)| id != 0x31 && limit != value)
}

/// Effect type 1 (grow) plays the grow sound, anything else the recovery sound.
fn use_sound(selection: &CampUseSelection) -> CampSound {
    if selection.grow() {
        CampSound::GrowItem
    } else {
        CampSound::UseItem
    }
}

/// Signed halfword add: >= 1000 stores 999, < 0 stores 0.
fn raise_stat(prefix: &mut [u8; 0x84], offset: usize, amount: i32) {
    let value = stat16(prefix, offset).wrapping_add(amount);
    let value = if value >= 1000 { 999 } else { value.max(0) };
    prefix[offset..offset + 2].copy_from_slice(&(value as i16).to_le_bytes());
}

impl SpecialEffectCollection {
    /// Runs the field special effect for one consumed item parameter (group 9,
    /// instance 0, flag 220 clear). Callers stage state and manager; 0x16 takes
    /// the P24 recovery path. Returns the feedback bits.
    fn execute_field_item(
        &mut self,
        state: &mut PersistentGameState,
        target: u32,
        word: u16,
        amount: i32,
        random: &mut EngineRandom,
    ) -> io::Result<u16> {
        let fail = |message: &str| unsupported(format!("Camp Use field SE{word:#06x}: {message}"));
        if word == 0 || word & 0xfff == 0 {
            return Ok(0);
        }
        if word >> 12 != 9 || state.flags.get(220) {
            return Err(fail("outside the field group9 dispatch"));
        }
        if !self.equipment_owned {
            return Err(fail("field manager is unowned"));
        }
        if !(1..305).contains(&target) {
            return Err(fail("target has no ordinary personal owner"));
        }
        let mut feedback = 0;
        let mut low = word & 0xfff;
        match low {
            0x0a..=0x13 => {
                // Abort the ailment(s) in categories 0/9/B/E, set byte 1's 0x04,
                // and byte 0's 0x01 when the target's ailment changed.
                let queer = |state: &PersistentGameState| {
                    state.people.get(target).map(|p| p.prefix()[0x54])
                };
                let before = queer(state);
                let ailments = if low == 0x13 { 1..10 } else { low - 9..low - 8 };
                for ailment in ailments {
                    for category in [0, 0x9000, 0xb000, 0xe000] {
                        self.abort_field_id(state, target, category | u32::from(ailment))?;
                    }
                }
                feedback |= FEEDBACK_CURE;
                if queer(state) != before {
                    feedback |= 1;
                }
            }
            0x17 => {
                // Percent of the clamped ceiling, signed / 100.
                feedback |= FEEDBACK_HP;
                if let Some(person) = state.people.get_mut(target) {
                    let life = CampUseLife::from_prefix(person.prefix());
                    let hp = life.recover(amount.wrapping_mul(life.ceiling()) / 100);
                    person.prefix_mut()[..4].copy_from_slice(&hp.to_le_bytes());
                }
            }
            0x5c => {
                // Nested group|0x17, then the Volty gauge of hero 1 when the
                // target joins the party, else of the target.
                feedback |=
                    self.execute_field_item(state, target, (word & 0xf000) | 0x17, amount, random)?;
                let owner = if state
                    .config
                    .party()
                    .iter()
                    .any(|&member| u32::from(member) == target)
                {
                    1
                } else {
                    target
                };
                if let Some(person) = state.people.get_mut(owner) {
                    let gauge = i32::from(person.prefix()[0x24])
                        .wrapping_add(amount.wrapping_mul(100) / 100);
                    person.prefix_mut()[0x24] = gauge.clamp(0, 100) as u8;
                }
            }
            0x2c..=0x34 => {
                // The grow family. 0x34 draws Random(open stats), or Random(5) + 0x2C
                // when none is below 999; 0x2D/0x32 write nothing.
                if let Some(person) = state.people.get_mut(target) {
                    let prefix = person.prefix_mut();
                    if low == 0x34 {
                        let open: Vec<u16> =
                            [(0x2c, 0x14), (0x2e, 0x18), (0x2f, 0x1c), (0x30, 0x20)]
                                .into_iter()
                                .filter(|&(_, offset)| stat16(prefix, offset) < 999)
                                .map(|(id, _)| id)
                                .collect();
                        low = if open.is_empty() {
                            0x2c + random.draw_modulo(5) as u16
                        } else {
                            open[random.draw_modulo(open.len() as u32) as usize]
                        };
                    }
                    match low {
                        0x2c => {
                            raise_stat(prefix, 0x14, amount);
                            feedback |= 0x40;
                        }
                        0x2e => {
                            raise_stat(prefix, 0x18, amount);
                            feedback |= 0x80;
                        }
                        0x2f => {
                            raise_stat(prefix, 0x1c, amount);
                            feedback |= 0x100;
                        }
                        0x30 => {
                            raise_stat(prefix, 0x20, amount);
                            feedback |= 0x200;
                        }
                        0x31 => {
                            // base+amount capped by the cap word, then HP lowered to the
                            // new ceiling or raised from negative.
                            let mut life = CampUseLife::from_prefix(prefix);
                            let base = life.base.wrapping_add(amount);
                            life.base = if life.cap < base {
                                life.cap
                            } else {
                                base.max(0)
                            };
                            let ceiling = life.ceiling();
                            let hp = if ceiling < life.hp {
                                ceiling
                            } else {
                                life.hp.max(0)
                            };
                            prefix[4..8].copy_from_slice(&life.base.to_le_bytes());
                            prefix[..4].copy_from_slice(&hp.to_le_bytes());
                            feedback |= FEEDBACK_MAX_HP;
                        }
                        0x33 => {
                            for offset in [0x14, 0x18, 0x1c, 0x20] {
                                raise_stat(prefix, offset, amount);
                            }
                            feedback |= 0x3c0;
                        }
                        _ => {}
                    }
                }
            }
            0x38 => {
                // Only group 9 is tested: the HP auto-cure is created with an
                // FLT_MAX duration outside battle, never starts and finishes at
                // once, so it leaves no field writer behind.
            }
            _ => return Err(fail("writer is unowned here")),
        }
        // Group 9 aborts the dispatched low in categories 0/1/9/B.
        self.replace_field_categories(state, target, 0x9000 | u32::from(low))?;
        Ok(feedback)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InventoryBank {
    Special,
    Normal,
}

/// A compact index alone cannot bind a four-byte possession row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseInventoryRow {
    pub index: u8,
    pub bank: InventoryBank,
    pub slot: u8,
    pub raw: ItemInfo,
}
impl CampUseInventoryRow {
    pub fn capture(inventory: &PersonalInventory, index: u8) -> Option<Self> {
        let raw = *inventory.get(u32::from(index))?;
        let first = inventory.special_count();
        let (bank, slot) = if usize::from(index) < first {
            (InventoryBank::Special, index)
        } else {
            (InventoryBank::Normal, (usize::from(index) - first) as u8)
        };
        Some(Self {
            index,
            bank,
            slot,
            raw,
        })
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for v in [
            u32::from(self.index),
            self.bank as u32,
            u32::from(self.slot),
            u32::from_le_bytes(self.raw.0),
        ] {
            fold(v);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseSelection {
    pub inventory_owner: u32,
    pub current_selector: u16,
    pub row: CampUseInventoryRow,
    pub parameter: [u8; 28],
    pub item_table_digest: [u8; 32],
    pub battle: bool,
    pub restriction: u32,
}
impl CampUseSelection {
    pub fn effect(&self) -> u16 {
        u16::from_le_bytes(self.parameter[6..8].try_into().unwrap())
    }
    pub fn amount(&self) -> i32 {
        i32::from_le_bytes(self.parameter[8..12].try_into().unwrap())
    }
    pub fn mode(&self) -> u8 {
        (self.parameter[0x15] >> 3) & 7
    }
    pub fn consumes(&self) -> bool {
        self.parameter[0x15] & 0x40 != 0
    }
    pub fn kind(&self) -> u8 {
        self.parameter[0x14] >> 4
    }
    /// The party status keeps this mode as its effect type: mode 1 is the grow
    /// family (grow sound and effect).
    pub fn grow(&self) -> bool {
        self.mode() == 1
    }
    /// Kind 6 tactics book: its tactic is read from parameter byte 0x18.
    pub fn book_tactic(&self) -> Option<u8> {
        (self.parameter[0x14] >> 4 == 6).then_some(self.parameter[0x18])
    }
    pub fn admitted(&self) -> bool {
        let usage = (self.parameter[0x15] >> 1) & 3;
        if !self.battle && self.book_tactic().is_some() {
            // The action window opens Target for any field-usable non-kind-4
            // row. Only SE 0x56 (learn tactic) has an owned field writer here.
            return self.inventory_owner > 0
                && self.inventory_owner < 305
                && self.row.raw.item() != 0
                && self.row.raw.quantity() != 0
                && !self.row.raw.equipped()
                && self.effect() == 0x9056
                && matches!(usage, 1 | 3)
                && (self.restriction == 0 || self.restriction == u32::from(self.row.raw.item()));
        }
        if self.battle {
            return self.inventory_owner > 0
                && self.inventory_owner < 305
                && self.row.raw.item() != 0
                && self.row.raw.quantity() != 0
                && !self.row.raw.equipped()
                && self.parameter[0x14] >> 4 == 7
                && matches!(usage, 2 | 3)
                && (self.restriction == 0 || self.restriction == u32::from(self.row.raw.item()));
        }
        // Any field-usable row except kind 4 (read, with a fade) opens the
        // party status. Its init and work are effect-generic; only effects
        // whose field SE writer is implemented here are accepted.
        self.inventory_owner > 0
            && self.inventory_owner < 305
            && !self.battle
            && self.row.raw.item() != 0
            && self.row.raw.quantity() != 0
            && !self.row.raw.equipped()
            && !matches!(self.kind(), 4 | 6)
            && field_effect_owned(self.effect())
            && matches!(self.mode(), 1 | 2 | 4)
            && matches!(usage, 1 | 3)
            && self.parameter[0x16] & 0x10 == 0
            && (self.restriction == 0 || self.restriction == u32::from(self.row.raw.item()))
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.inventory_owner);
        fold(u32::from(self.current_selector));
        self.row.fold_digest(fold);
        for v in self
            .parameter
            .chunks_exact(4)
            .chain(self.item_table_digest.chunks_exact(4))
        {
            fold(u32::from_le_bytes(v.try_into().unwrap()));
        }
        fold(u32::from(self.battle));
        fold(self.restriction);
    }
}

/// The camp keeps a first-positive prefix of four config party words, read
/// back as a count and indexed ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CampUseProvider {
    pub characters: [u32; CAMP_USE_CAPACITY],
    pub count: u8,
}
impl CampUseProvider {
    pub fn from_native_entries(entries: &[i32]) -> io::Result<Self> {
        let mut result = Self::default();
        for &entry in entries.iter().take(CAMP_USE_CAPACITY) {
            if entry <= 0 {
                break;
            }
            if entry >= 305 {
                return Err(unsupported(
                    "Camp Use external personal provider is unowned",
                ));
            }
            // Every positive word is stored; there is no duplicate test.
            let slot = usize::from(result.count);
            result.characters[slot] = entry as u32;
            result.count += 1;
        }
        Ok(result)
    }
    pub fn entries(&self) -> &[u32] {
        &self.characters[..usize::from(self.count)]
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.count));
        for id in self.characters {
            fold(id);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseLife {
    pub hp: i32,
    pub base: i32,
    pub modifier: i32,
    pub cap: i32,
    pub state: u8,
}
impl CampUseLife {
    pub fn from_prefix(bytes: &[u8; 0x84]) -> Self {
        let word = |offset| i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        Self {
            hp: word(0),
            base: word(4),
            modifier: word(8),
            cap: word(12),
            state: bytes[0x54],
        }
    }
    pub fn ceiling(self) -> i32 {
        let sum = self.base.wrapping_add(self.modifier);
        if sum < 0 { 0 } else { sum.min(self.cap) }
    }
    pub fn eligible(self) -> bool {
        self.state != 10 && self.hp != self.ceiling()
    }
    /// Signed wrapping adds, upper branch before lower branch.
    pub fn recover(self, amount: i32) -> i32 {
        let value = self.hp.wrapping_add(amount);
        let ceiling = self.ceiling();
        if value > ceiling {
            ceiling
        } else if value < 0 {
            0
        } else {
            value
        }
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for v in [
            self.hp as u32,
            self.base as u32,
            self.modifier as u32,
            self.cap as u32,
            u32::from(self.state),
        ] {
            fold(v);
        }
    }
}

/// One P24 recovery write (prepare_camp_recovery_9016), applied at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseHpPatch {
    pub character: u32,
    pub before: i32,
    pub after: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampUsePhase {
    Selecting,
    Asking,
    AskResult,
    EffectVisible,
    ReturnVisible,
    TargetDone,
    ActionResultPending,
    ConsumePending,
    Consumed,
    Cancelled,
}

/// Only immutable tracks checked against the source are kept here. No later global
/// cache is consulted when a checkpoint restores this child.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct CampUseGeometry {
    digest: [u8; 32],
    #[serde_as(as = "Vec<(_, crate::snapshot::Shared)>")]
    tracks: Vec<(u16, Arc<Paf>)>,
    anchor_alias: i16,
    card_alias: i16,
    ask_alias: i16,
    fx_alias: i16,
    enemy_alias: i16,
}
impl CampUseGeometry {
    fn load(layout: &CampCursorLayout, book: bool, grow: bool, warning: bool) -> io::Result<Self> {
        Self::load_context(layout, false, book, grow, warning)
    }
    fn load_context(
        layout: &CampCursorLayout,
        battle: bool,
        book: bool,
        grow: bool,
        warning: bool,
    ) -> io::Result<Self> {
        let mut tracks = Vec::new();
        for id in [250, 252, 256, 258, 260, 262, 136, 92, 94, 458]
            .into_iter()
            .chain(
                battle
                    .then_some([490, 492, 494, 496, 498])
                    .into_iter()
                    .flatten(),
            )
            // Effect type 1 plays PAF 0x1C8, not 0x1CA. Grow mode adds the
            // ability window: setup 0x1C2, entry 0x1C4, exit 0x1C6.
            .chain(grow.then_some([456, 450, 452, 454]).into_iter().flatten())
            // The order-get window: setup 0x1CC, entry 0x1CE, exit 0x1D0.
            .chain(book.then_some([460, 462, 464]).into_iter().flatten())
            .chain(warning.then_some([758, 760]).into_iter().flatten())
        {
            let source = layout
                .use_member(id)
                .ok_or_else(|| unsupported(format!("Camp Use source PAF5/{id} is unavailable")))?;
            if source.attribute != 0 || source.duration == u16::MAX {
                return Err(unsupported(format!(
                    "Camp Use source PAF5/{id} animation unsupported"
                )));
            }
            tracks.push((id, source));
        }
        // The party cards' slide (0x10C right, 0x10E left) when the cursor
        // reaches or leaves the enemy. Loaded when present; a missing member
        // leaves the slide out instead of refusing the Use.
        if battle {
            for id in [268, 270] {
                if let Some(source) = layout.use_member(id)
                    && source.attribute == 0
                    && source.duration != u16::MAX
                {
                    tracks.push((id, source));
                }
            }
        }
        Ok(Self {
            digest: *layout.source_digest(),
            tracks,
            anchor_alias: layout.use_alias(250, true),
            card_alias: layout.use_alias(252, true),
            ask_alias: layout.use_alias(136, true),
            // The alias of the effect member this child plays.
            fx_alias: layout.use_alias(if grow { 456 } else { 458 }, true),
            enemy_alias: layout.use_alias(490, true),
        })
    }
    fn member(&self, id: u16) -> Arc<Paf> {
        self.member_opt(id).unwrap()
    }
    fn member_opt(&self, id: u16) -> Option<Arc<Paf>> {
        self.tracks
            .iter()
            .find(|(n, _)| *n == id)
            .map(|(_, paf)| paf.clone())
    }
    fn anchor(&self, slot: usize, wide: bool) -> Option<[i16; 2]> {
        self.member(250)
            .evaluate(0.0, [if wide { self.anchor_alias } else { 0 }, 0])
            .primitives
            .get(slot)?
            .position
    }
    fn retained_bytes(&self) -> usize {
        self.tracks.capacity() * std::mem::size_of::<(u16, Arc<Paf>)>()
            + self
                .tracks
                .iter()
                .map(|(_, p)| {
                    std::mem::size_of::<Paf>()
                        + 2 * std::mem::size_of::<usize>()
                        + cursor_paf_heap_bytes(p)
                })
                .sum::<usize>()
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for bytes in self.digest.chunks_exact(4) {
            fold(u32::from_le_bytes(bytes.try_into().unwrap()));
        }
        for alias in [
            self.anchor_alias,
            self.card_alias,
            self.ask_alias,
            self.fx_alias,
            self.enemy_alias,
        ] {
            fold(alias as u32);
        }
        fold(self.tracks.len() as u32);
        for (id, _) in &self.tracks {
            fold(u32::from(*id));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseTargetCard {
    pub character: u32,
    pub eligible: bool,
    pub admitted_life: CampUseLife,
    pub before_life: Option<CampUseLife>,
    pub after_life: Option<CampUseLife>,
    pub presentation: Option<CampPartyCard>,
    /// Feedback bits for a card the use effect ran on (all cards in mode 4,
    /// else the selected one), distinct from the life's ailment byte.
    pub feedback: u16,
    pub window: CampPafWindow,
    /// The card's HP and ceiling before the use. Enemy cards (a different
    /// class) have none.
    pub before_status: Option<[i32; 2]>,
    /// Object 13 as the last update left it in grow mode; None keeps the base
    /// update's live HP number (hp, ceiling, 4 digits).
    pub hp_number: Option<CampUseHpNumber>,
}

/// In grow mode the HP number draws 0x80050F69 when the live ceiling exceeds
/// the stored one (which it then raises), else 0x80000000.
pub const HP_RAISED_COLOUR: u32 = 0x8005_0F69;
pub const HP_GROW_COLOUR: u32 = 0x8000_0000;

/// Grow-mode object 13 (HP "cur/max", 4 digits), set after the base update
/// from the stored HP and ceiling. The number keeps the template alpha and
/// takes RGB from `colour`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseHpNumber {
    pub hp: i32,
    pub max: i32,
    pub colour: u32,
}

impl CampUseTargetCard {
    /// Stores the life's HP and clamped ceiling.
    fn set_before_status(&mut self, life: CampUseLife) {
        self.before_status = Some([life.hp, life.ceiling()]);
    }
    /// A missing life returns before the number is set, so the previous colour
    /// stays (it persists until the next update).
    fn update_hp_number(&mut self, life: Option<CampUseLife>, grow: bool) {
        let (true, Some(life), Some([hp, ceiling])) = (grow, life, self.before_status.as_mut())
        else {
            return;
        };
        let mut colour = HP_GROW_COLOUR;
        if *ceiling < life.ceiling() {
            *ceiling = life.ceiling();
            colour = HP_RAISED_COLOUR;
        }
        self.hp_number = Some(CampUseHpNumber {
            hp: *hp,
            max: *ceiling,
            colour,
        });
    }
}

/// An unchanged ability row keeps the template (colour -1), a rise draws
/// 0x80050F69, a fall 0x80500A00.
pub const STAT_LOWERED_COLOUR: u32 = 0x8050_0A00;

/// One of objects 6..9 (3 digits) as it was last set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseStatNumber {
    pub value: i32,
    pub colour: u32,
}

/// The four rows: strength and defense (status halfwords +14/+16 and +18/+1A
/// plus the first equipped weapon/armour value), then the +1C/+1E and +20/+22
/// sums, each clamped to 0..999.
pub fn ability_stats(
    person: &crate::personal::PersonalData,
    items: &ItemParameters<'_>,
) -> io::Result<[i32; 4]> {
    let prefix = person.prefix();
    let pair = |offset| stat16(prefix, offset) + stat16(prefix, offset + 2);
    Ok([
        pair(0x14) + super::party_equipped_stat(person, items, 1)?,
        pair(0x18) + super::party_equipped_stat(person, items, 2)?,
        pair(0x1c),
        pair(0x20),
    ]
    .map(|value| value.clamp(0, 999)))
}

/// Grow mode's strength, defense, evasion and luck rows for the selected
/// card's character. Init stores the before stats, sets up (0x1C2), enters
/// (0x1C4) and updates; a card move or the party status's deletion deletes it
/// (exit 0x1C6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseAbility {
    pub character: u32,
    /// The card whose party status object (slot + 5) placed the window.
    pub slot: u8,
    /// The stats before the use. Only init writes it, so repeated uses keep
    /// comparing against the opening stats.
    pub before: Option<[i32; 4]>,
    /// Objects 2..9 as the last update left them; it returns before writing any
    /// without a life.
    pub numbers: Option<[CampUseStatNumber; 4]>,
    /// Feedback bits 0x40/0x80/0x100/0x200 play effect 0x1C8 at objects 10..13.
    /// Deleting the window's effects clears it.
    pub effects: u16,
    pub window: CampPafWindow,
    /// Which window this is among the live ability windows (the open one
    /// and those playing their exit), so its Camp text stays its own.
    #[serde(default)]
    pub serial: u32,
}

impl CampUseAbility {
    /// The update, each row through the high/low colour rule.
    fn update(&mut self, now: Option<[i32; 4]>) {
        let (Some(now), Some(before)) = (now, self.before) else {
            return;
        };
        self.numbers = Some(std::array::from_fn(|row| CampUseStatNumber {
            value: now[row],
            colour: match before[row].cmp(&now[row]) {
                std::cmp::Ordering::Equal => u32::MAX,
                std::cmp::Ordering::Less => HP_RAISED_COLOUR,
                std::cmp::Ordering::Greater => STAT_LOWERED_COLOUR,
            },
        }));
    }
    /// The primitives (objects 10..13) whose effect the use enabled.
    pub fn effect_objects(&self) -> Vec<usize> {
        [0x40u16, 0x80, 0x100, 0x200]
            .into_iter()
            .enumerate()
            .filter(|&(_, bit)| self.effects & bit != 0)
            .map(|(row, _)| 9 + row)
            .collect()
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.character);
        fold(u32::from(self.slot));
        fold(u32::from(self.before.is_some()));
        for value in self.before.unwrap_or_default() {
            fold(value as u32);
        }
        fold(u32::from(self.numbers.is_some()));
        for number in self.numbers.iter().flatten() {
            fold(number.value as u32);
            fold(number.colour);
        }
        fold(u32::from(self.effects));
        self.window.fold_digest(fold);
    }
}

/// Battle target rows are kept independently of persistent cards. The enemy
/// uses number 0xFFFFFFFF; its actual number supplies the dynamic label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BattleCampTarget {
    pub actor: Option<ActorId>,
    pub character: u32,
    pub instance: u16,
    /// For an enemy, the record variant its name row is matched with.
    pub model_variant: u8,
    pub enemy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseLastAsk {
    pub yes: bool,
    pub result: u8,
    pub entry_clock_bits: u32,
    pub window: CampPafWindow,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampItemUse {
    pub selection: CampUseSelection,
    pub token: u64,
    pub provider: CampUseProvider,
    pub cards: Vec<CampUseTargetCard>,
    pub battle_targets: Vec<BattleCampTarget>,
    pub selected: u8,
    pub all: bool,
    pub phase: CampUsePhase,
    pub ask: Option<CampUseLastAsk>,
    pub effect_timer_bits: u32,
    /// The clock of the use effect's PAF animation children. They play their own
    /// PAF (456/458, 37/43 frames) from creation, independent of the 16-frame
    /// effect expiry, until they are deleted at their end or the use's windows go.
    pub fx_clock_bits: u32,
    pub return_timer_bits: u32,
    pub result: u8,
    pub input_release: bool,
    /// Kind 6's order-get window (tactic acquired).
    pub order_get: Option<CampPafWindow>,
    /// The card's effects were deleted; the window only exits now.
    pub order_get_deleted: bool,
    /// The item warning window and its camp message; None once its exit starts.
    pub warning: Option<(u16, CampPafWindow)>,
    pub warning_exit: Option<CampPafWindow>,
    /// Grow mode's ability window for the selected card, and deleted
    /// ones still playing their exit with their last numbers.
    pub ability: Option<CampUseAbility>,
    pub ability_exits: Vec<CampUseAbility>,
    /// The id (index + 1) of the party point the cursor last left; 0 from the
    /// constructor. Right on the enemy point returns to it.
    #[serde(default)]
    pub return_point: u8,
    /// A second Cursor sound owed by this frame's input: the push played one and
    /// the cursor link another (Right on the enemy with no point to return to).
    /// The caller plays it and clears it.
    #[serde(default)]
    pub extra_cursor: bool,
    geometry: CampUseGeometry,
}
/// The Use target cursor of the party status, as an index into the cards.
/// Returns the next index and how many Cursor sounds play (the push's and the
/// link's are separate requests).
///
/// A new Right on the enemy point moves to the point last left and plays Cursor
/// whether or not such a point exists; when that moved the cursor the links are
/// skipped, otherwise they are followed on the repeat word, Up, Down, Left,
/// Right in that order. One target at a time rings every point on Up/Down and,
/// with an enemy, links Left from every other point to the enemy and Right from
/// the enemy to point 0. The all-target modes (4/5) have card 0 and, with an
/// enemy, the enemy point: Down and Right lead to the enemy, Up and Left back.
fn target_cursor_step(
    all: bool,
    count: usize,
    enemy: Option<usize>,
    old: usize,
    return_point: u8,
    pressed: u16,
    directions: u16,
) -> (usize, u8) {
    use crate::pad::{DOWN, LEFT, RIGHT, UP};
    if count == 0 {
        return (old, 0);
    }
    let pushed = pressed & RIGHT != 0 && enemy == Some(old);
    if pushed {
        let back = usize::from(return_point);
        if (1..=count).contains(&back) && (!all || back == 1) && back - 1 != old {
            return (back - 1, 1);
        }
    }
    let link = |mask: u16| -> Option<usize> {
        if directions & mask == 0 {
            return None;
        }
        if all {
            let enemy = enemy?;
            return match mask {
                DOWN | RIGHT if old == 0 && enemy != 0 => Some(enemy),
                UP | LEFT if old == enemy && enemy != 0 => Some(0),
                _ => None,
            };
        }
        match mask {
            UP => Some((old + count - 1) % count),
            DOWN => Some((old + 1) % count),
            LEFT => enemy.filter(|&enemy| enemy != old),
            RIGHT => enemy.filter(|&enemy| enemy == old).map(|_| 0),
            _ => None,
        }
    };
    // A followed link plays Cursor after the move even when it leads back
    // to the same point (a one-card ring).
    let pushed = u8::from(pushed);
    match [UP, DOWN, LEFT, RIGHT].into_iter().find_map(link) {
        Some(next) => (next, pushed + 1),
        None => (old, pushed),
    }
}

/// The warning window's camp message for an invalid target.
fn warning_message(selection: &CampUseSelection) -> Option<u16> {
    if selection.battle {
        None
    } else if selection.book_tactic().is_some() {
        Some(0x36)
    } else if selection.mode() == 1 {
        Some(0x37)
    } else {
        None
    }
}

impl CampItemUse {
    fn new_battle(
        selection: CampUseSelection,
        token: u64,
        provider: CampUseProvider,
        mut targets: Vec<(BattleCampTarget, CampUseLife, Option<CampPartyCard>, bool)>,
        layout: &CampCursorLayout,
        sync: f32,
    ) -> io::Result<Self> {
        if !selection.battle || !selection.admitted() || token == 0 {
            return Err(unsupported("battle Camp Use source selection is invalid"));
        }
        let geometry = CampUseGeometry::load_context(layout, true, false, false, false)?;
        let all = matches!(selection.mode(), 4 | 5);
        let direct_ask = selection.effect() & 0xfff == 0x7a;
        if direct_ask {
            targets.clear();
        }
        if !direct_ask && targets.is_empty() {
            return Err(unsupported("battle Camp Use has no target rows"));
        }
        let mut cards = Vec::new();
        let mut battle_targets = Vec::new();
        for (target, life, presentation, eligible) in targets {
            let setup = if target.enemy { 490 } else { 252 };
            let mut window = CampPafWindow::with_setup(setup, geometry.member(setup), sync)
                .ok_or_else(|| unsupported("battle Camp Use card Setup is absent"))?;
            // An item-use card always takes the immediate entry.
            let entry = if target.enemy { 492 } else { 256 };
            if !window.play(entry, geometry.member(entry), true, sync) {
                return Err(unsupported("battle Camp Use card entry is absent"));
            }
            cards.push(CampUseTargetCard {
                character: if target.enemy {
                    u32::MAX
                } else {
                    target.character
                },
                eligible,
                admitted_life: life,
                before_life: None,
                after_life: None,
                presentation,
                feedback: 0,
                window,
                before_status: None,
                hp_number: None,
            });
            if !target.enemy {
                // Init: store the before status, then the base init's update.
                let card = cards.last_mut().unwrap();
                card.set_before_status(life);
                card.update_hp_number(Some(life), selection.grow());
            }
            battle_targets.push(target);
        }
        let selected = if matches!(selection.mode(), 3 | 5)
            && battle_targets.last().is_some_and(|target| target.enemy)
        {
            (cards.len() - 1) as u8
        } else {
            0
        };
        for (slot, card) in cards.iter_mut().enumerate() {
            if all || slot == usize::from(selected) {
                let id = if battle_targets[slot].enemy { 496 } else { 260 };
                card.window.play(id, geometry.member(id), true, sync);
            }
        }
        let ask = if direct_ask {
            let mut window = CampPafWindow::with_setup(136, geometry.member(136), sync)
                .ok_or_else(|| unsupported("battle Camp Use LastAsk Setup is absent"))?;
            if !window.play(92, geometry.member(92), true, sync) {
                return Err(unsupported("battle Camp Use LastAsk entry is absent"));
            }
            Some(CampUseLastAsk {
                yes: true,
                result: 0,
                entry_clock_bits: 0,
                window,
            })
        } else {
            None
        };
        Ok(Self {
            selection,
            token,
            provider,
            cards,
            battle_targets,
            selected,
            all,
            return_point: 0,
            extra_cursor: false,
            phase: if direct_ask {
                CampUsePhase::Asking
            } else {
                CampUsePhase::Selecting
            },
            ask,
            effect_timer_bits: 0,
            fx_clock_bits: 0,
            return_timer_bits: 0,
            result: 0,
            input_release: true,
            order_get: None,
            order_get_deleted: false,
            warning: None,
            warning_exit: None,
            ability: None,
            ability_exits: Vec::new(),
            geometry,
        })
    }
    fn new(
        selection: CampUseSelection,
        token: u64,
        provider: CampUseProvider,
        people: &PersonalStore,
        layout: &CampCursorLayout,
        valid: &[bool],
        sync: f32,
    ) -> io::Result<Self> {
        if !selection.admitted() || token == 0 || provider.count == 0 {
            return Err(unsupported(
                "Camp Use source kind/effect/mode/provider is outside the owned field writers",
            ));
        }
        let book = selection.book_tactic().is_some();
        let geometry = CampUseGeometry::load(
            layout,
            book,
            selection.grow() && !book,
            warning_message(&selection).is_some(),
        )?;
        // Kind 6 builds one card for the current character at object 1
        // (anchor slot 0), valid per the tactic check.
        let targets = if book {
            vec![selection.inventory_owner]
        } else {
            provider.entries().to_vec()
        };
        if valid.len() != targets.len() {
            return Err(unsupported(
                "Camp Use IsCharaValid rows do not match its cards",
            ));
        }
        let mut cards = Vec::new();
        for (slot, &character) in targets.iter().enumerate() {
            let life = CampUseLife::from_prefix(
                people
                    .get(character)
                    .ok_or_else(|| unsupported("Camp Use target life data is absent"))?
                    .prefix(),
            );
            let mut window = CampPafWindow::with_setup(252, geometry.member(252), sync)
                .ok_or_else(|| unsupported("Camp Use card Setup animation unsupported"))?;
            // The card's validity byte.
            let eligible = valid[slot];
            // An item-use card always takes the immediate entry.
            if !window.play(256, geometry.member(256), true, sync) {
                return Err(unsupported("Camp Use card entry animation unsupported"));
            }
            let anchor = geometry
                .anchor(slot, false)
                .ok_or_else(|| unsupported("Camp Use target anchor is absent"))?;
            let point = if eligible { 5 } else { 6 };
            let settled = geometry.member(252).evaluate(0.0, anchor);
            CursorObject::from_primitive(
                settled
                    .primitives
                    .get(point)
                    .ok_or_else(|| unsupported("Camp Use card point is absent"))?,
                [0, 0],
            )
            .ok_or_else(|| unsupported("Camp Use card point geometry is absent"))?;
            // The FX anchor is object 22, checked separately.
            if settled
                .primitives
                .get(21)
                .and_then(|p| p.position)
                .is_none()
            {
                return Err(unsupported("Camp Use recovery effect anchor is absent"));
            }
            cards.push(CampUseTargetCard {
                character,
                eligible,
                admitted_life: life,
                before_life: None,
                after_life: None,
                presentation: None,
                feedback: 0,
                window,
                before_status: None,
                hp_number: None,
            });
            // Init: store the before status, then the base init's update.
            let card = cards.last_mut().unwrap();
            card.set_before_status(life);
            card.update_hp_number(Some(life), selection.grow());
        }
        let all = selection.mode() == 4;
        for (slot, card) in cards.iter_mut().enumerate() {
            if all || slot == 0 {
                card.window.play(260, geometry.member(260), true, sync);
            }
        }
        Ok(Self {
            selection,
            token,
            provider,
            cards,
            battle_targets: Vec::new(),
            selected: 0,
            all,
            phase: CampUsePhase::Selecting,
            ask: None,
            effect_timer_bits: 0,
            fx_clock_bits: 0,
            return_timer_bits: 0,
            result: 0,
            input_release: true,
            order_get: None,
            order_get_deleted: false,
            warning: None,
            warning_exit: None,
            ability: None,
            ability_exits: Vec::new(),
            return_point: 0,
            extra_cursor: false,
            geometry,
        })
    }
    /// The enemy card's index: the enemy flag is set only with an enemy target,
    /// and its card is the last point.
    fn enemy_point(&self) -> Option<usize> {
        self.battle_targets
            .last()
            .filter(|target| target.enemy)
            .map(|_| self.battle_targets.len() - 1)
            .filter(|&index| index < self.cards.len())
    }
    /// Cursor move start. One target at a time: leaving a party point plays 0x106
    /// on it and remembers its id; leaving the enemy slides every card left (the
    /// enemy card's 0x1F2); a party point then plays 0x104, the enemy slides
    /// every card right (the enemy card's 0x1F0). The all-target modes only slide
    /// left (to card 0) or right on every card. The party cards' own slides
    /// (0x10E/0x10C) are not played here.
    fn move_target_cursor(&mut self, old: usize, next: usize, sync: f32) {
        let enemy = self.enemy_point();
        // Slide right (to the enemy) or left (from it) on every card:
        // the enemy card's 0x1F0/0x1F2, a party card's 0x10C/0x10E.
        let slide = |plays: &mut Vec<(usize, u16)>, right: bool| {
            for card in 0..self.cards.len() {
                let id = match (enemy == Some(card), right) {
                    (true, true) => 496,
                    (true, false) => 498,
                    (false, true) => 268,
                    (false, false) => 270,
                };
                plays.push((card, id));
            }
        };
        let mut plays = Vec::new();
        if self.all {
            if enemy.is_some() {
                slide(&mut plays, enemy == Some(next));
            }
        } else {
            if enemy == Some(old) {
                slide(&mut plays, false);
            } else {
                plays.push((old, 262));
                self.return_point = (old + 1) as u8;
            }
            if enemy == Some(next) {
                slide(&mut plays, true);
            } else {
                plays.push((next, 260));
            }
        }
        for (card, id) in plays {
            if let Some(source) = self.geometry.member_opt(id) {
                self.cards[card].window.play(id, source, true, sync);
            }
        }
        self.selected = next as u8;
    }
    pub fn effect_timer(&self) -> f32 {
        f32::from_bits(self.effect_timer_bits)
    }
    pub fn fx_clock(&self) -> f32 {
        f32::from_bits(self.fx_clock_bits)
    }
    pub fn return_timer(&self) -> f32 {
        f32::from_bits(self.return_timer_bits)
    }
    /// The field effect is applied and the list has not yet removed the item.
    /// No undo record exists for this span; the old name stays for the Camp
    /// exit/cancel and save gates.
    pub fn has_hp_lease(&self) -> bool {
        !self.selection.battle
            && matches!(
                self.phase,
                CampUsePhase::EffectVisible
                    | CampUsePhase::ReturnVisible
                    | CampUsePhase::TargetDone
                    | CampUsePhase::ActionResultPending
                    | CampUsePhase::ConsumePending
            )
    }
    fn windows_idle(&self) -> bool {
        self.cards.iter().all(|card| card.window.idle())
            && self.ask.as_ref().is_none_or(|ask| ask.window.idle())
            && self.order_get.as_ref().is_none_or(CampPafWindow::idle)
            && self.warning.is_none()
            && self.warning_exit.as_ref().is_none_or(CampPafWindow::idle)
            && self
                .ability
                .as_ref()
                .is_none_or(|ability| ability.window.idle())
            && self
                .ability_exits
                .iter()
                .all(|ability| ability.window.idle())
    }
    /// The warning window replays 0x2F8 as its exit; the owner forgets it
    /// immediately.
    fn delete_warning(&mut self, sync: f32) {
        if let Some((_, mut window)) = self.warning.take() {
            window.play_exit(760, self.geometry.member(760), sync);
            self.warning_exit = Some(window);
        }
    }
    /// The order-get window plays exit 0x1D0. The card's effect deletion issues
    /// it once and forgets the child.
    fn delete_order_get(&mut self, sync: f32) {
        if !self.order_get_deleted
            && let Some(window) = self.order_get.as_mut()
        {
            self.order_get_deleted = true;
            window.play_exit(464, self.geometry.member(464), sync);
        }
    }
    pub fn card_anchor(&self, slot: usize, wide: bool) -> Option<[i16; 2]> {
        if self
            .battle_targets
            .get(slot)
            .is_some_and(|target| target.enemy)
        {
            // The enemy class stores its translation as 0,0.
            return Some([0, 0]);
        }
        self.geometry.anchor(slot, wide)
    }
    pub fn enemy_alias(&self, wide: bool) -> i16 {
        if wide { self.geometry.enemy_alias } else { 0 }
    }
    /// The window exists only in grow mode (effect type 1 outside kind 6).
    /// Battle Use never builds it.
    pub fn ability_owned(&self) -> bool {
        !self.selection.battle && self.selection.grow() && self.selection.book_tactic().is_none()
    }
    /// Delete the previous window (its exit 0x1C6 plays after its effects are
    /// deleted), then build one for the selected card. `stats` is the
    /// character's rows now, None without a life (the before status and the
    /// update both return early).
    fn open_ability(&mut self, stats: Option<[i32; 4]>, sync: f32) -> io::Result<()> {
        self.delete_ability(sync);
        let slot = self.selected;
        let character = self.cards[usize::from(slot)].character;
        if self.geometry.anchor(usize::from(slot) + 4, false).is_none() {
            return Err(unsupported("Camp Use ability window anchor is absent"));
        }
        let mut window = CampPafWindow::with_setup(450, self.geometry.member(450), sync)
            .ok_or_else(|| unsupported("Camp Use ability window Setup animation unsupported"))?;
        if !window.play(452, self.geometry.member(452), true, sync) {
            return Err(unsupported(
                "Camp Use ability window entry animation unsupported",
            ));
        }
        let serial = self
            .ability_exits
            .iter()
            .map(|exit| exit.serial)
            .max()
            .map_or(0, |serial| serial.wrapping_add(1));
        let mut ability = CampUseAbility {
            character,
            slot,
            before: stats,
            numbers: None,
            effects: 0,
            window,
            serial,
        };
        ability.update(stats);
        self.ability = Some(ability);
        Ok(())
    }
    fn delete_ability(&mut self, sync: f32) {
        if let Some(mut ability) = self.ability.take() {
            ability.effects = 0;
            ability
                .window
                .play_exit(454, self.geometry.member(454), sync);
            self.ability_exits.push(ability);
        }
    }
    /// The party status object (slot + 5): member 250 primitive slot + 4.
    pub fn ability_anchor(&self, slot: u8, wide: bool) -> Option<[i16; 2]> {
        self.geometry.anchor(usize::from(slot) + 4, wide)
    }
    /// The effect plays at the object's sprite, as `fx_anchor_at` does.
    pub fn ability_fx_anchor(&self, object: usize, wide: bool) -> Option<[i16; 2]> {
        let ability = self.ability.as_ref()?;
        let anchor = self.ability_anchor(ability.slot, wide)?;
        let local = ability
            .window
            .pose()
            .evaluate(0.0, [0, 0])
            .primitives
            .get(object)?
            .position?;
        Some([
            anchor[0].wrapping_add(local[0]).wrapping_add(if wide {
                self.geometry.fx_alias
            } else {
                0
            }),
            anchor[1].wrapping_add(local[1]),
        ])
    }
    fn exit_cards(&mut self, sync: f32) {
        // The party status deletes the ability window first.
        self.delete_ability(sync);
        for (slot, card) in self.cards.iter_mut().enumerate() {
            let id = if self
                .battle_targets
                .get(slot)
                .is_some_and(|target| target.enemy)
            {
                494
            } else {
                258
            };
            card.window.play_exit(id, self.geometry.member(id), sync);
        }
    }
    pub fn card_alias(&self, wide: bool) -> i16 {
        if wide { self.geometry.card_alias } else { 0 }
    }
    pub fn ask_alias(&self, wide: bool) -> i16 {
        if wide { self.geometry.ask_alias } else { 0 }
    }
    /// Effect type 1 plays PAF 0x1C8, else 0x1CA.
    pub fn fx_member(&self) -> u16 {
        if self.selection.grow() { 456 } else { 458 }
    }
    pub fn fx_pose(&self) -> Option<Paf> {
        // Kind 6 creates the order-get window instead of the recovery FX.
        if !matches!(
            self.phase,
            CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible
        ) || self.selection.book_tactic().is_some()
        {
            return None;
        }
        // The effect window plays its whole flipbook on its own clock, not
        // just the 16 frames the effect timer runs before the expiry update.
        Some(
            self.geometry
                .member_opt(self.fx_member())?
                .evaluate(self.fx_clock(), [0, 0])
                .snapshot(),
        )
    }
    /// The use effect plays at object 22 for feedback bits 0x10 and 0x20, and at
    /// object 6 for byte 1's 0x04. Returns primitive slots.
    pub fn fx_objects(&self, slot: usize) -> Vec<usize> {
        let Some(card) = self.cards.get(slot) else {
            return Vec::new();
        };
        [(FEEDBACK_HP, 21), (FEEDBACK_MAX_HP, 21), (FEEDBACK_CURE, 5)]
            .into_iter()
            .filter(|&(bit, _)| card.feedback & bit != 0)
            .map(|(_, object)| object)
            .collect()
    }
    /// All-target rows run the use effect on every card, other rows only on the
    /// selected one; all read the shared feedback word.
    fn set_feedback(&mut self, feedback: u16) {
        let selected = usize::from(self.selected);
        for (slot, card) in self.cards.iter_mut().enumerate() {
            if self.all || slot == selected {
                card.feedback = feedback;
            }
        }
        // Then the ability window's use effect.
        if let Some(ability) = self.ability.as_mut() {
            ability.effects = feedback & 0x3c0;
        }
    }
    /// Before the item is consumed: store the before status on every card when
    /// the all flag is set, else on the selected card; kind 6 marks the tactics
    /// book there instead.
    fn set_before_status(&mut self, people: &PersonalStore) {
        let selected = usize::from(self.selected);
        let book = self.selection.book_tactic().is_some();
        for (slot, card) in self.cards.iter_mut().enumerate() {
            if (self.all || (slot == selected && !book))
                && let Some(person) = people.get(card.character)
            {
                card.set_before_status(CampUseLife::from_prefix(person.prefix()));
            }
        }
    }
    /// Cards the work updates: every card when the all flag is set, else the
    /// selected one.
    fn updated_slots(&self) -> Vec<usize> {
        (0..self.cards.len())
            .filter(|&slot| self.all || slot == usize::from(self.selected))
            .collect()
    }
    /// Item consumption: modes 4/5 visit every provider id, other rows the
    /// selected card's character.
    fn consume_targets(&self) -> Vec<u32> {
        if self.all {
            self.provider.entries().to_vec()
        } else {
            vec![self.cards[usize::from(self.selected)].character]
        }
    }
    pub fn fx_anchor(&self, slot: usize, wide: bool) -> Option<[i16; 2]> {
        self.fx_anchor_at(slot, 21, wide)
    }
    pub fn fx_anchor_at(&self, slot: usize, object: usize, wide: bool) -> Option<[i16; 2]> {
        let anchor = self.card_anchor(slot, wide)?;
        let local = self
            .cards
            .get(slot)?
            .window
            .pose()
            .evaluate(0.0, [0, 0])
            .primitives
            .get(object)?
            .position?;
        Some([
            anchor[0].wrapping_add(local[0]).wrapping_add(if wide {
                self.geometry.fx_alias
            } else {
                0
            }),
            anchor[1].wrapping_add(local[1]),
        ])
    }
    pub fn point_object(&self, point: CampCursorPoint, wide: bool) -> Option<CursorObject> {
        match point {
            CampCursorPoint::ItemsUseCard(slot) => {
                let card = self.cards.get(usize::from(slot))?;
                let pool = card.window.pose().evaluate(0.0, [0, 0]);
                let mut anchor = self.card_anchor(usize::from(slot), wide)?;
                let enemy = self
                    .battle_targets
                    .get(usize::from(slot))
                    .is_some_and(|target| target.enemy);
                anchor[0] = anchor[0].wrapping_add(if enemy {
                    self.enemy_alias(wide)
                } else {
                    self.card_alias(wide)
                });
                CursorObject::from_primitive(
                    pool.primitives.get(if card.eligible { 5 } else { 6 })?,
                    anchor,
                )
            }
            CampCursorPoint::ItemsUseAll => {
                let pool = self.cards.first()?.window.pose().evaluate(0.0, [0, 0]);
                let mut anchor = self.card_anchor(0, wide)?;
                anchor[0] = anchor[0].wrapping_add(self.card_alias(wide));
                CursorObject::from_primitive(pool.primitives.get(6)?, anchor)
            }
            CampCursorPoint::ItemsUseAsk(no) => {
                let ask = self.ask.as_ref()?;
                let pool = ask.window.pose().evaluate(0.0, [0, 0]);
                CursorObject::from_primitive(
                    pool.primitives.get(if no == 0 { 5 } else { 7 })?,
                    [self.ask_alias(wide), 0],
                )
            }
            _ => None,
        }
    }
    pub fn cursor_point(&self) -> Option<CampCursorPoint> {
        match self.phase {
            CampUsePhase::Selecting => Some(if self.all {
                CampCursorPoint::ItemsUseAll
            } else {
                CampCursorPoint::ItemsUseCard(self.selected)
            }),
            CampUsePhase::Asking => Some(CampCursorPoint::ItemsUseAsk(u8::from(
                !self.ask.as_ref()?.yes,
            ))),
            _ => None,
        }
    }
    pub fn run_primitives(&mut self, sync: f32) {
        for card in &mut self.cards {
            card.window.run_primitives(sync);
        }
        for ability in self.ability.iter_mut().chain(&mut self.ability_exits) {
            ability.window.run_primitives(sync);
        }
        if let Some(window) = &mut self.order_get {
            window.run_primitives(sync);
        }
        for window in self
            .warning
            .iter_mut()
            .map(|(_, window)| window)
            .chain(self.warning_exit.iter_mut())
        {
            window.run_primitives(sync);
        }
        if let Some(ask) = &mut self.ask {
            ask.window.run_primitives(sync);
        }
    }
    pub fn run_windows(&mut self, sync: f32) {
        for card in &mut self.cards {
            card.window.run_window(sync);
        }
        for ability in self.ability.iter_mut().chain(&mut self.ability_exits) {
            ability.window.run_window(sync);
        }
        // A finished exit is the deleted window's last frame.
        self.ability_exits.retain(|ability| !ability.window.idle());
        if let Some(window) = &mut self.order_get {
            window.run_window(sync);
        }
        for window in self
            .warning
            .iter_mut()
            .map(|(_, window)| window)
            .chain(self.warning_exit.iter_mut())
        {
            window.run_window(sync);
        }
        if self.warning_exit.as_ref().is_some_and(CampPafWindow::idle) {
            self.warning_exit = None;
        }
        if let Some(ask) = &mut self.ask {
            ask.window.run_window(sync);
            if self.phase == CampUsePhase::Asking {
                ask.entry_clock_bits =
                    (f32::from_bits(ask.entry_clock_bits) + sync.max(0.0)).to_bits();
            }
        }
    }
    pub fn input(
        &mut self,
        held: u16,
        pressed: u16,
        directions: u16,
        sync: f32,
    ) -> Option<CampSound> {
        if self.input_release {
            if held == 0 && pressed == 0 {
                self.input_release = false;
            }
            return None;
        }
        match self.phase {
            CampUsePhase::Selecting => {
                // A shown warning takes confirm/cancel and is dismissed without a
                // sound.
                if self.warning.is_some() {
                    if pressed & (crate::pad::confirm_button() | crate::pad::cancel_button()) != 0 {
                        self.delete_warning(sync);
                    }
                    return None;
                }
                // The card's push tests confirm before cancel: with both pressed,
                // confirm acts and cancel is not read.
                let busy = self.cards.iter().any(|card| !card.window.idle())
                    || self.ask.as_ref().is_some_and(|ask| !ask.window.idle());
                if pressed & crate::pad::confirm_button() == 0
                    && pressed & crate::pad::cancel_button() != 0
                {
                    self.result = 1;
                    self.phase = CampUsePhase::Cancelled;
                    self.exit_cards(sync);
                    return Some(CampSound::Cancel);
                }
                if busy {
                    return None;
                }
                if pressed & crate::pad::confirm_button() != 0 {
                    let valid = if self.all {
                        self.cards.iter().any(|card| card.eligible)
                    } else {
                        self.cards[usize::from(self.selected)].eligible
                    };
                    if !valid {
                        // Kind 6 shows 0x36 (already learned), mode 1 shows 0x37;
                        // other rows only warn.
                        if let Some(message) = warning_message(&self.selection) {
                            let mut window =
                                CampPafWindow::with_setup(758, self.geometry.member(758), sync)?;
                            window.play(760, self.geometry.member(760), true, sync);
                            self.warning = Some((message, window));
                        }
                        return Some(CampSound::Warning);
                    }
                    let mut window =
                        CampPafWindow::with_setup(136, self.geometry.member(136), sync)?;
                    if !window.play(92, self.geometry.member(92), true, sync) {
                        return None;
                    }
                    // The target's push leaves the ask's answer at 0; its init
                    // selects Yes. Count's separate default differs.
                    self.ask = Some(CampUseLastAsk {
                        yes: true,
                        result: 0,
                        entry_clock_bits: 0,
                        window,
                    });
                    self.phase = CampUsePhase::Asking;
                    self.input_release = true;
                    return Some(CampSound::Ok);
                }
                let old = usize::from(self.selected);
                let count = self.cards.len();
                let (next, cursors) = target_cursor_step(
                    self.all,
                    count,
                    self.enemy_point(),
                    old,
                    self.return_point,
                    pressed,
                    directions,
                );
                if next != old {
                    self.move_target_cursor(old, next, sync);
                }
                if cursors > 0 {
                    self.extra_cursor = cursors > 1;
                    return Some(CampSound::Cursor);
                }
            }
            CampUsePhase::Asking => {
                let ask = self.ask.as_mut()?;
                if !ask.window.idle() || f32::from_bits(ask.entry_clock_bits) < 9.0 {
                    return None;
                }
                if pressed & crate::pad::cancel_button() != 0
                    || pressed & crate::pad::confirm_button() != 0
                {
                    // The last-ask push tests confirm before cancel: Confirm decides on
                    // the cursor's answer.
                    let confirm = pressed & crate::pad::confirm_button() != 0;
                    let yes = confirm && ask.yes;
                    ask.result = if yes { 2 } else { 1 };
                    self.phase = CampUsePhase::AskResult;
                    self.input_release = true;
                    // Confirm on Yes blocks the camp's exit shortcut (true), not a
                    // sound; confirm on No plays OK and cancel Cancel. The use effect
                    // owns the field recovery sound.
                    return if yes {
                        None
                    } else if confirm {
                        Some(CampSound::Ok)
                    } else {
                        Some(CampSound::Cancel)
                    };
                }
                if directions & crate::pad::UP != 0 {
                    ask.yes = true;
                    return Some(CampSound::Cursor);
                }
                if directions & crate::pad::DOWN != 0 {
                    ask.yes = false;
                    return Some(CampSound::Cursor);
                }
            }
            CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible => {
                if pressed & crate::pad::confirm_button() != 0
                    && self.selection.book_tactic().is_some()
                {
                    // Kind 6 deletes its effect, then ends.
                    self.delete_order_get(sync);
                    self.phase = CampUsePhase::TargetDone;
                    self.result = 2;
                } else if pressed & crate::pad::confirm_button() != 0 {
                    // With the return timer stopped, the skip updates the cards
                    // (World::run_camp_use_input) and starts it; the effect timer keeps
                    // running. Item consumption never runs again.
                    if self.phase == CampUsePhase::EffectVisible {
                        self.end_effect();
                    } else {
                        self.phase = CampUsePhase::TargetDone;
                        self.result = 2;
                    }
                }
            }
            _ => {}
        }
        None
    }
    fn end_effect(&mut self) {
        if self.phase == CampUsePhase::EffectVisible {
            self.phase = CampUsePhase::ReturnVisible;
            self.return_timer_bits = 0;
        }
    }
    /// The effect timer runs from the use effect until it passes 16, also after a
    /// skip (which only starts the return timer). Expiry updates the cards (the
    /// return value), stops the effect timer (0x7F7FFFFF) and restarts the return
    /// timer at 0.
    fn advance_effect(&mut self, sync: f32) -> bool {
        let mut update = false;
        if matches!(
            self.phase,
            CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible
        ) {
            // The PAF animation keeps running its window's PAF; past the end it
            // holds the last (hidden) key.
            self.fx_clock_bits = (self.fx_clock() + sync.max(0.0))
                .min(FX_CLOCK_LIMIT)
                .to_bits();
        }
        if matches!(
            self.phase,
            CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible
        ) && self.effect_timer_bits != f32::MAX.to_bits()
        {
            self.effect_timer_bits = (self.effect_timer() + sync.max(0.0)).to_bits();
            if self.effect_timer() > 16.0 {
                update = true;
                self.effect_timer_bits = f32::MAX.to_bits();
                self.phase = CampUsePhase::ReturnVisible;
                self.return_timer_bits = 0;
            }
        }
        if self.phase == CampUsePhase::ReturnVisible && self.selection.book_tactic().is_some() {
            // Kind 6 holds the order-get window until 600, deletes the effect,
            // then finishes after 610.
            self.return_timer_bits = (self.return_timer() + sync.max(0.0)).to_bits();
            if self.return_timer() > 610.0 {
                self.phase = CampUsePhase::TargetDone;
                self.result = 2;
            } else if self.return_timer() > 600.0 {
                self.delete_order_get(sync);
            }
        } else if self.phase == CampUsePhase::ReturnVisible {
            self.return_timer_bits = (self.return_timer() + sync.max(0.0)).to_bits();
            if self.return_timer() > 30.0 {
                self.phase = CampUsePhase::TargetDone;
                self.result = 2;
            }
        }
        update
    }
    pub fn retained_bytes(&self) -> usize {
        self.cards.capacity() * std::mem::size_of::<CampUseTargetCard>()
            + self.battle_targets.capacity() * std::mem::size_of::<BattleCampTarget>()
            + self
                .cards
                .iter()
                .map(|card| card.window.retained_bytes())
                .sum::<usize>()
            + self
                .ask
                .as_ref()
                .map_or(0, |ask| ask.window.retained_bytes())
            + self
                .order_get
                .as_ref()
                .map_or(0, CampPafWindow::retained_bytes)
            + self
                .warning
                .iter()
                .map(|(_, window)| window)
                .chain(self.warning_exit.iter())
                .map(CampPafWindow::retained_bytes)
                .sum::<usize>()
            + self.ability_exits.capacity() * std::mem::size_of::<CampUseAbility>()
            + self
                .ability
                .iter()
                .chain(&self.ability_exits)
                .map(|ability| ability.window.retained_bytes())
                .sum::<usize>()
            + self.geometry.retained_bytes()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.selection.fold_digest(fold);
        fold(self.token as u32);
        fold((self.token >> 32) as u32);
        self.provider.fold_digest(fold);
        fold(u32::from(self.selected));
        fold(u32::from(self.return_point));
        fold(u32::from(self.all));
        fold(self.phase as u32);
        fold(self.effect_timer_bits);
        fold(self.fx_clock_bits);
        fold(self.return_timer_bits);
        fold(u32::from(self.result));
        fold(u32::from(self.input_release));
        self.geometry.fold_digest(fold);
        fold(self.battle_targets.len() as u32);
        for target in &self.battle_targets {
            fold(u32::from(target.actor.is_some()));
            if let Some(actor) = target.actor {
                fold(u32::from(actor.index));
                fold(actor.generation);
            }
            fold(target.character);
            fold(u32::from(target.instance));
            fold(u32::from(target.model_variant));
            fold(u32::from(target.enemy));
        }
        fold(self.cards.len() as u32);
        for card in &self.cards {
            fold(card.character);
            fold(u32::from(card.eligible));
            card.admitted_life.fold_digest(fold);
            for life in [card.before_life, card.after_life] {
                fold(u32::from(life.is_some()));
                if let Some(life) = life {
                    life.fold_digest(fold);
                }
            }
            fold(u32::from(card.feedback));
            card.window.fold_digest(fold);
            fold(u32::from(card.before_status.is_some()));
            for word in card.before_status.unwrap_or_default() {
                fold(word as u32);
            }
            fold(u32::from(card.hp_number.is_some()));
            if let Some(number) = card.hp_number {
                fold(number.hp as u32);
                fold(number.max as u32);
                fold(number.colour);
            }
            fold(u32::from(card.presentation.is_some()));
            if let Some(p) = card.presentation {
                for v in [
                    u32::from(p.character),
                    u32::from(p.level),
                    u32::from(p.experience_group),
                    p.total_experience as u32,
                    p.hp,
                    p.max_hp,
                    u32::from(p.skill),
                    u32::from(p.skill_rank),
                    u32::from(p.skill_known),
                    u32::from(p.face_variant),
                    u32::from(p.leader),
                ] {
                    fold(v);
                }
                for word in p.name_words {
                    fold(u32::from(word));
                }
            }
        }
        fold(u32::from(self.ask.is_some()));
        if let Some(ask) = &self.ask {
            fold(u32::from(ask.yes));
            fold(u32::from(ask.result));
            fold(ask.entry_clock_bits);
            ask.window.fold_digest(fold);
        }
        fold(u32::from(self.order_get_deleted));
        fold(
            self.warning
                .as_ref()
                .map_or(0, |(message, _)| u32::from(*message)),
        );
        for window in self
            .warning
            .iter()
            .map(|(_, window)| window)
            .chain(self.warning_exit.iter())
        {
            window.fold_digest(fold);
        }
        fold(u32::from(self.order_get.is_some()));
        if let Some(window) = &self.order_get {
            window.fold_digest(fold);
        }
        fold(u32::from(self.ability.is_some()));
        if let Some(ability) = &self.ability {
            ability.fold_digest(fold);
        }
        fold(self.ability_exits.len() as u32);
        for ability in &self.ability_exits {
            ability.fold_digest(fold);
        }
    }
}

impl World {
    pub fn capture_camp_use_selection(
        &self,
        index: u8,
        flags: &EventFlags,
    ) -> io::Result<CampUseSelection> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use persistent inventory owner is absent"))?;
        let selector = seed.state.config.current_character();
        let owner = self.resolve_inventory_character(u32::from(selector))?;
        let inventory = &seed
            .state
            .people
            .get(owner)
            .ok_or_else(|| unsupported("Camp Use inventory personal is absent"))?
            .inventory;
        let row = CampUseInventoryRow::capture(inventory, index)
            .ok_or_else(|| unsupported("Camp Use selected possession row disappeared"))?;
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        Ok(CampUseSelection {
            inventory_owner: owner,
            current_selector: selector,
            row,
            parameter: *table.record(u32::from(row.raw.item()))?.bytes(),
            item_table_digest: source_digest(bytes),
            battle: flags.get(220),
            restriction: u32::from_le_bytes(
                seed.state.config.bytes()[0x520..0x524].try_into().unwrap(),
            ),
        })
    }
    fn camp_use_selection_live(&self, expected: CampUseSelection, flags: &EventFlags) -> bool {
        self.capture_camp_use_selection(expected.row.index, flags)
            .is_ok_and(|live| live == expected && live.admitted())
    }
    pub(crate) fn capture_camp_use_provider(&mut self) -> io::Result<()> {
        if self.game_mode.menu.active
            && self.game_mode.menu.kind == 3
            && self.game_mode.menu.items_use_provider.is_none()
        {
            let Some(seed) = self.session_seed.as_ref() else {
                return Ok(());
            };
            // Party words are read as halfwords, not words: upper-word leader
            // metadata is deliberately excluded before the signed-positive test.
            let party = seed.state.config.party();
            self.game_mode.menu.items_use_provider = Some(CampUseProvider::from_native_entries(
                &party[..4]
                    .iter()
                    .map(|id| i32::from(*id))
                    .collect::<Vec<_>>(),
            )?);
        }
        Ok(())
    }
    pub(crate) fn start_camp_item_use(
        &mut self,
        flags: &EventFlags,
        sync: f32,
    ) -> io::Result<bool> {
        let Some(action) = self.game_mode.menu.items_action else {
            return Ok(false);
        };
        let selection = action
            .use_source
            .ok_or_else(|| unsupported("Camp Use action has no source selection"))?;
        if !self.camp_use_selection_live(selection, flags) {
            return Err(unsupported("Camp Use source/context changed before start"));
        }
        if selection.battle {
            return self.start_battle_camp_item_use(selection, sync);
        }
        self.require_field_effect_context()?;
        if !selection.admitted() {
            return Err(unsupported("Camp Use source kind/effect/mode is unowned"));
        }
        let manager = self
            .special_effects
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use field special-effect manager is absent"))?;
        if !manager.equipment_owned {
            return Err(unsupported(
                "Camp Use field special-effect manager is read-only",
            ));
        }
        let provider = self
            .game_mode
            .menu
            .items_use_provider
            .ok_or_else(|| unsupported("Camp Use ordinary party provider is absent"))?;
        let layout = self
            .camp_cursor_layout
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use original target geometry is absent"))?;
        let token = self
            .game_mode
            .menu
            .items_use_sequence
            .checked_add(1)
            .ok_or_else(|| unsupported("Camp Use sequence exhausted"))?;
        let people = &self.session_seed.as_ref().unwrap().state.people;
        let valid = if let Some(id) = selection.book_tactic() {
            // A tactic below 0x32 that is not yet learned.
            vec![id < 0x32 && !flags.get(0x3b6 + u32::from(id))]
        } else {
            // Field rows: modes 1/2 ask the item-used check for the card; mode 4
            // accepts every card when any provider id passes; other modes are
            // valid. Current is the config's current character.
            let current = people.get(selection.inventory_owner).map(|p| p.prefix());
            let used = |character: u32| {
                field_item_used(
                    people.get(character).map(|p| p.prefix()),
                    current,
                    selection.effect(),
                )
            };
            let any = provider.entries().iter().any(|&id| used(id));
            provider
                .entries()
                .iter()
                .map(|&id| match selection.mode() {
                    1 | 2 => used(id),
                    4 => any,
                    _ => true,
                })
                .collect()
        };
        let mut child = CampItemUse::new(selection, token, provider, people, layout, &valid, sync)?;
        for card in &mut child.cards {
            card.presentation = self.camp_use_card_presentation(card.character);
        }
        if child.ability_owned() {
            let stats = self.camp_use_ability_stats(child.cards[0].character)?;
            child.open_ability(stats, sync)?;
        }
        self.game_mode.menu.items_use_sequence = token;
        self.game_mode.menu.items_use = Some(child);
        self.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
        Ok(true)
    }

    fn battle_camp_hero(&self) -> Option<ActorId> {
        let number = u32::from(self.session_seed.as_ref()?.state.config.current_character());
        self.battle
            .characters
            .iter()
            .find(|character| {
                !character.effect
                    && character.order.character == number
                    && character.order.instance == 0
            })
            .map(|character| character.actor)
    }

    /// The first same-team instance is selected. HP ceiling and ailment checks
    /// belong only to the field item-used check; battle asks whether it is live.
    fn battle_camp_item_eligible(&self, number: u32, effect: u16) -> bool {
        let character = self.battle.characters.iter().find(|character| {
            !character.effect && character.team == 0 && character.order.character == number
        });
        match character {
            Some(character) => character.live() && effect & 0xfff != 0x7c,
            None => effect & 0xfff == 0x7c,
        }
    }

    fn start_battle_camp_item_use(
        &mut self,
        selection: CampUseSelection,
        sync: f32,
    ) -> io::Result<bool> {
        if !self.battle.active() || self.battle.scene_mode != 3 {
            return Err(unsupported("battle Camp Use has no live battle camp owner"));
        }
        let provider = self
            .game_mode
            .menu
            .items_use_provider
            .ok_or_else(|| unsupported("battle Camp Use party provider is absent"))?;
        let orders = self
            .battle
            .runtime
            .as_ref()
            .ok_or_else(|| unsupported("battle Camp Use order owner is absent"))?
            .setup()
            .orders();
        let mut targets = Vec::new();
        // The provider is indexed by the number of accepted order rows, and
        // the source provider count is repeated as the outer loop bound.
        for _ in 0..provider.count {
            let Some(&number) = provider.entries().get(targets.len()) else {
                break;
            };
            for order in orders
                .iter()
                .filter(|order| order.flags.team() == 0 && order.character == number)
            {
                let character = self.battle.characters.iter().find(|character| {
                    character.order.character == number
                        && character.order.instance == order.instance
                });
                let life = CampUseLife::from_prefix(
                    self.session_seed
                        .as_ref()
                        .ok_or_else(|| unsupported("battle Camp party session seed is absent"))?
                        .state
                        .people
                        .get(number)
                        .ok_or_else(|| unsupported("battle Camp party life is absent"))?
                        .prefix(),
                );
                let mut presentation = self.camp_use_card_presentation(number);
                if let (Some(facts), Some(character)) = (&mut presentation, character) {
                    facts.hp = character.hp;
                    facts.max_hp = character.hp_max;
                }
                targets.push((
                    BattleCampTarget {
                        actor: character.map(|character| character.actor),
                        character: number,
                        instance: order.instance as u16,
                        model_variant: order.flags.model_variant(),
                        enemy: false,
                    },
                    life,
                    presentation,
                    self.battle_camp_item_eligible(number, selection.effect()),
                ));
            }
        }
        let all = matches!(selection.mode(), 4 | 5);
        if !all
            && selection.effect() & 0xfff != 0x7c
            && let Some(target) = self
                .battle_camp_hero()
                .and_then(|hero| self.battle.character(hero)?.target)
                .and_then(|target| self.battle.character(target))
        {
            // The enemy window has no party card life/face owner.
            targets.push((
                BattleCampTarget {
                    actor: Some(target.actor),
                    character: target.order.character,
                    instance: target.order.instance as u16,
                    // The enemy's name row is chosen by its record variant.
                    model_variant: target.order.flags.enemy_variant(),
                    enemy: true,
                },
                CampUseLife {
                    hp: target.hp as i32,
                    base: target.hp_max as i32,
                    modifier: 0,
                    cap: target.hp_max as i32,
                    state: target.ailment,
                },
                None,
                true,
            ));
        }
        let token = self
            .game_mode
            .menu
            .items_use_sequence
            .checked_add(1)
            .ok_or_else(|| unsupported("battle Camp Use sequence exhausted"))?;
        let layout = self
            .camp_cursor_layout
            .as_ref()
            .ok_or_else(|| unsupported("battle Camp Use source PAF geometry is absent"))?;
        let child = CampItemUse::new_battle(selection, token, provider, targets, layout, sync)?;
        self.game_mode.menu.items_use_sequence = token;
        self.game_mode.menu.items_use = Some(child);
        self.game_mode.menu.items_focus = Some(CampItemsFocus::Use);
        Ok(true)
    }

    fn queue_battle_camp_item_use(
        &mut self,
        child: &CampItemUse,
        flags: &EventFlags,
    ) -> io::Result<()> {
        if !self.camp_use_selection_live(child.selection, flags) {
            return Err(unsupported(
                "battle Camp Use source changed before accepted Ask Work",
            ));
        }
        // Item consumption stores the use in one slot, so a later accepted
        // Use in the same Camp (possible after a kept row, whose item data
        // does not end Camp) replaces the earlier one, and exit 2 runs only
        // the last.
        self.battle.progression.pending_camp_item_uses.clear();
        let Some(hero) = self.battle_camp_hero() else {
            return Ok(());
        };
        let selected = child
            .cards
            .get(usize::from(child.selected))
            // Number 0 when there is no target window.
            .map_or(0, |card| card.character);
        let mut item = ItemUse {
            number: u32::from(child.selection.row.raw.item()),
            target_type: battle_item_use_target_type(
                child.selection.mode(),
                child.selection.effect(),
                selected,
            ),
            motion_variant: 0,
            target: None,
            revive_identity: None,
        };
        if matches!(item.target_type, 3 | 4) {
            let identity = if selected == u32::MAX {
                self.battle
                    .character(hero)
                    .and_then(|character| character.target)
                    .and_then(|target| self.battle.character(target))
                    .map(|target| (target.order.character, target.order.instance))
            } else {
                self.battle
                    .runtime
                    .as_ref()
                    .ok_or_else(|| unsupported("battle Camp Use order owner is absent"))?
                    .setup()
                    .orders()
                    .iter()
                    .find(|order| order.character == selected && order.flags.team() == 0)
                    .map(|order| (order.character, order.instance))
                    .or(Some((selected, 0)))
            };
            let Some((number, instance)) = identity else {
                return Ok(());
            };
            if item.target_type == 4 {
                item.revive_identity = Some((number as u16, instance as u16));
            } else {
                item.target = self
                    .battle
                    .characters
                    .iter()
                    .find(|character| {
                        character.order.character == number && character.order.instance == instance
                    })
                    .map(|character| character.actor);
                if item.target.is_none() {
                    return Ok(());
                }
            }
        }
        self.battle
            .progression
            .pending_camp_item_uses
            .push(super::battle_effects::BattleCampItemUse { actor: hero, item });
        Ok(())
    }
    /// For SE 0x16: the before status on the cards, the P24 HP writes, then the
    /// use sound. The writes happen at once and are never backed out; the item
    /// leaves the list later.
    fn apply_camp_use_recovery(&mut self, child: &mut CampItemUse) -> io::Result<()> {
        self.require_field_effect_context()?;
        let targets = child.consume_targets();
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use persistent personal owner is absent"))?;
        let manager = self
            .special_effects
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use field manager disappeared"))?;
        let patches = manager.prepare_camp_recovery_9016(
            &seed.state.people,
            &targets,
            child.selection.amount(),
        )?;
        // Only HP is written: the ailment byte and every other prefix byte stay.
        let people = &mut self.session_seed.as_mut().unwrap().state.people;
        child.set_before_status(people);
        for patch in &patches {
            let Some(person) = people.get_mut(patch.character) else {
                continue;
            };
            let before = CampUseLife::from_prefix(person.prefix());
            person.prefix_mut()[..4].copy_from_slice(&patch.after.to_le_bytes());
            let after = CampUseLife::from_prefix(person.prefix());
            if let Some(card) = child
                .cards
                .iter_mut()
                .find(|card| card.character == patch.character)
            {
                card.before_life = Some(before);
                card.after_life = Some(after);
                card.feedback = FEEDBACK_HP;
            }
        }
        child.phase = CampUsePhase::EffectVisible;
        // The card facts stay until the work's update (update_camp_use_cards).
        child.effect_timer_bits = 0;
        child.fx_clock_bits = 0;
        child.return_timer_bits = 0;
        self.play_camp_sound(use_sound(&child.selection));
        Ok(())
    }
    /// The ability rows for `character`; None when the character has no life
    /// record (both the before status and the update return before writing).
    fn camp_use_ability_stats(&self, character: u32) -> io::Result<Option<[i32; 4]>> {
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(None);
        };
        let Some(person) = seed.state.people.get(character) else {
            return Ok(None);
        };
        let bytes = &seed.resources.item_parameters;
        let items = ItemParameters::parse(bytes, bytes.len() / 28)?;
        ability_stats(person, &items).map(Some)
    }
    /// Updates the cards the work selects: the base update redraws the live facts
    /// (it returns early without a life), then grow mode overrides object 13.
    /// Enemy cards are a different class.
    fn update_camp_use_cards(&self, child: &mut CampItemUse) {
        let grow = child.selection.grow();
        for slot in child.updated_slots() {
            if child.battle_targets.get(slot).is_some_and(|t| t.enemy) {
                continue;
            }
            let card = &mut child.cards[slot];
            if let Some(facts) = self.camp_use_card_presentation(card.character) {
                card.presentation = Some(facts);
            }
            let life = self
                .session_seed
                .as_ref()
                .and_then(|seed| seed.state.people.get(card.character))
                .map(|person| CampUseLife::from_prefix(person.prefix()));
            card.update_hp_number(life, grow);
        }
    }
    /// For every field writer except 0x16: the before status, the item's special
    /// effect per target, the use effect, then the use sound. The writes happen at
    /// once and are never backed out. The staged copy only keeps a refusal of an
    /// unowned writer from leaving half a batch; all of it publishes here.
    fn apply_camp_use_field_effect(
        &mut self,
        child: &mut CampItemUse,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.require_field_effect_context()?;
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use persistent personal owner is absent"))?;
        let mut manager = self
            .special_effects
            .clone()
            .ok_or_else(|| unsupported("Camp Use field manager disappeared"))?;
        let mut state = seed.state.clone();
        let mut staged_random = random.clone();
        let mut feedback = 0;
        for target in child.consume_targets() {
            feedback |= manager.execute_field_item(
                &mut state,
                target,
                child.selection.effect(),
                child.selection.amount(),
                &mut staged_random,
            )?;
        }
        // The before status reads the lives before the writes.
        child.set_before_status(&seed.state.people);
        for card in &mut child.cards {
            let before = seed.state.people.get(card.character);
            let after = state.people.get(card.character);
            if let (Some(before), Some(after)) = (before, after)
                && before.prefix() != after.prefix()
            {
                card.before_life = Some(CampUseLife::from_prefix(before.prefix()));
                card.after_life = Some(CampUseLife::from_prefix(after.prefix()));
            }
        }
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = Some(manager);
        *random = staged_random;
        child.set_feedback(feedback);
        child.phase = CampUsePhase::EffectVisible;
        // The card facts stay until the work's update (update_camp_use_cards).
        child.effect_timer_bits = 0;
        child.fx_clock_bits = 0;
        child.return_timer_bits = 0;
        self.play_camp_sound(use_sound(&child.selection));
        Ok(())
    }
    /// Kind 6: mark the tactics book, then consume the item, whose SE 0x56
    /// (group 9, field only, value below 0x32) sets config flag 0x3B6+value there
    /// and then, before the use effect opens the order-get window (setup 0x1CC,
    /// entry 0x1CE).
    fn apply_camp_use_book(
        &mut self,
        child: &mut CampItemUse,
        flags: &mut EventFlags,
        sync: f32,
    ) -> io::Result<()> {
        self.require_field_effect_context()?;
        let mut window = CampPafWindow::with_setup(460, child.geometry.member(460), sync)
            .ok_or_else(|| unsupported("Camp Use OrderGet Setup animation unsupported"))?;
        if !window.play(462, child.geometry.member(462), true, sync) {
            return Err(unsupported("Camp Use OrderGet entry animation unsupported"));
        }
        let value = child.selection.amount();
        if child.selection.effect() >> 12 == 9 && !flags.get(220) && (0..0x32).contains(&value) {
            flags.set(0x3b6 + value as u32, true);
            if let Some(seed) = self.session_seed.as_mut() {
                seed.state
                    .update_script_domains(flags, seed.state.global_values);
            }
        }
        child.order_get = Some(window);
        child.order_get_deleted = false;
        child.phase = CampUsePhase::EffectVisible;
        child.effect_timer_bits = 0;
        child.fx_clock_bits = 0;
        child.return_timer_bits = 0;
        // Books are mode 1: they play the grow sound too.
        self.play_camp_sound(use_sound(&child.selection));
        Ok(())
    }
    /// The list removes the item with the action window's result 4 and count 1.
    /// No owner, or a row without parameter byte 0x15 bit 0x40, returns at once.
    /// In the field a byte 0x16 bit 0x10 row is deleted outright and any other
    /// loses `count` with the result ignored; then config flag 0x1B5 is cleared.
    /// Nothing here refuses or undoes anything.
    fn consume_camp_use(&mut self, child: &CampItemUse, flags: &mut EventFlags) -> io::Result<()> {
        if !child.selection.consumes() {
            return Ok(());
        }
        let Some(seed) = self.session_seed.as_mut() else {
            return Ok(());
        };
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let Some(person) = seed.state.people.get_mut(child.selection.inventory_owner) else {
            return Ok(());
        };
        if child.selection.parameter[0x16] & 0x10 != 0 {
            person
                .inventory
                .delete_possession_item(u32::from(child.selection.row.index));
        } else {
            person.inventory.set_possession_item(
                &table,
                u32::from(child.selection.row.raw.item()),
                -1,
            )?;
        }
        flags.set(437, false);
        seed.state
            .update_script_domains(flags, seed.state.global_values);
        Ok(())
    }
    /// There is no Camp Use hold on writes: HP and other writers write directly while a
    /// Use is on screen and nothing is undone. Kept only for its callers outside
    /// Camp.
    pub(crate) fn require_camp_use_write_access(
        &mut self,
        _character: Option<u32>,
        _domain: &str,
    ) -> io::Result<()> {
        Ok(())
    }
    /// The Camp owner is going away (task end, accepted exit, save): the Use
    /// windows go with it and nothing is undone. An applied effect stays, and an
    /// item the list has not removed yet stays in the list.
    pub fn cancel_camp_item_use_for_owner_change(&mut self, _domain: &str) -> io::Result<()> {
        self.game_mode.menu.items_use = None;
        if self.game_mode.menu.items_focus == Some(CampItemsFocus::Use) {
            self.game_mode.menu.items_focus = Some(CampItemsFocus::Action);
        }
        Ok(())
    }
    pub(crate) fn run_camp_use_input(
        &mut self,
        pad: crate::pad::Ps2PadState,
        directions: u16,
        sync: f32,
    ) {
        let Some(mut child) = self.game_mode.menu.items_use.take() else {
            return;
        };
        let before = child.phase;
        let sound = child.input(pad.held, pad.pressed, directions, sync);
        // LastAsk Yes blocks the camp's exit shortcut.
        if before == CampUsePhase::Asking
            && child.phase == CampUsePhase::AskResult
            && child.ask.as_ref().is_some_and(|ask| ask.result == 2)
        {
            self.game_mode.menu.no_exit_shortcut = true;
        }
        // The skip updates the cards in the same work (not the ability window,
        // which only the effect expiry updates).
        if before == CampUsePhase::EffectVisible && child.phase == CampUsePhase::ReturnVisible {
            self.update_camp_use_cards(&mut child);
        }
        // A card move rebuilds the ability window.
        if child
            .ability
            .as_ref()
            .is_some_and(|ability| ability.slot != child.selected)
        {
            let character = child.cards[usize::from(child.selected)].character;
            let opened = self
                .camp_use_ability_stats(character)
                .and_then(|stats| child.open_ability(stats, sync));
            if let Err(error) = opened {
                self.refuse_accuracy("CB10c", format!("Camp Use ability window: {error}"));
            }
        }
        let extra_cursor = std::mem::take(&mut child.extra_cursor);
        self.game_mode.menu.items_use = Some(child);
        if let Some(sound) = sound {
            self.play_camp_sound(sound);
        }
        if extra_cursor {
            self.play_camp_sound(CampSound::Cursor);
        }
    }
    /// At most one old child result crosses a work boundary in one frame.
    /// `random` is the Random(unsigned) table (SE 0x34's draw).
    pub(crate) fn advance_camp_item_use(
        &mut self,
        flags: &mut EventFlags,
        random: &mut EngineRandom,
        sync: f32,
    ) -> io::Result<bool> {
        let Some(mut child) = self.game_mode.menu.items_use.take() else {
            return Ok(false);
        };
        let phase = child.phase;
        let result = (|| {
            match phase {
                CampUsePhase::AskResult => {
                    if child.ask.as_ref().unwrap().result == 2 {
                        if child.selection.battle {
                            self.queue_battle_camp_item_use(&child, flags)?;
                            // Battle deletion bypasses the recovery display timers.
                            // Consumption stays with the action.
                            child.phase = CampUsePhase::TargetDone;
                            child.result = 2;
                            child.exit_cards(sync);
                        } else if child.selection.book_tactic().is_some() {
                            self.apply_camp_use_book(&mut child, flags, sync)?;
                        } else if child.selection.effect() & 0xfff == 0x16 {
                            self.apply_camp_use_recovery(&mut child)?;
                        } else {
                            self.apply_camp_use_field_effect(&mut child, random)?;
                        }
                    } else {
                        if child.selection.battle && child.selection.effect() & 0xfff == 0x7a {
                            child.phase = CampUsePhase::Cancelled;
                            child.result = 1;
                        } else {
                            child.phase = CampUsePhase::Selecting;
                        }
                    }
                    // Target work consumes the completed LastAsk before its deletion
                    // starts. Recovery does not wait for its retirement.
                    child.ask.as_mut().unwrap().window.play_exit(
                        94,
                        child.geometry.member(94),
                        sync,
                    );
                    Ok(true)
                }
                CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible => {
                    if child.advance_effect(sync) {
                        self.update_camp_use_cards(&mut child);
                        // The ability window's update follows the cards'.
                        if let Some(character) = child.ability.as_ref().map(|a| a.character) {
                            let stats = self.camp_use_ability_stats(character)?;
                            child.ability.as_mut().unwrap().update(stats);
                        }
                    }
                    Ok(false)
                }
                CampUsePhase::TargetDone | CampUsePhase::ActionResultPending => {
                    // The action work maps Use's target result 2 to result 4/count 1,
                    // marks the action done and deletes Target.
                    if let Some(action) = self.game_mode.menu.items_action.as_mut() {
                        action.result = 4;
                        action.count = 1;
                    }
                    child.exit_cards(sync);
                    child.phase = CampUsePhase::ConsumePending;
                    Ok(true)
                }
                CampUsePhase::ConsumePending => {
                    if child.selection.battle {
                        // Item data mode 4 returns at once for a row without parameter
                        // byte 0x15 bit 0x40. A consumed row with flag 220 set requests
                        // the direct exit, plays OK and clears flag 0x1B5; it does not
                        // remove the row.
                        if child.selection.consumes() {
                            self.play_camp_sound(super::game_mode::CampSound::Ok);
                            flags.set(437, false);
                            if let Some(seed) = self.session_seed.as_mut() {
                                seed.state.flags.set(437, false);
                            }
                            self.game_mode.menu.request = Some(super::game_mode::CampRequest::Exit);
                        }
                        // The list work runs either way: delete the action window,
                        // rebuild the list and its cursor, arm the icons and unblock the
                        // exit shortcut. A kept row leaves Camp open on the list; the
                        // stored use waits for exit 2's battle item use.
                        child.phase = CampUsePhase::Consumed;
                        self.game_mode.menu.items_action = None;
                        self.game_mode.menu.no_exit_shortcut = false;
                        self.game_mode.menu.items_focus = Some(CampItemsFocus::List);
                        self.game_mode.menu.items_view.icons_armed = true;
                        self.refresh_camp_presentations(Some(flags))?;
                        return Ok(true);
                    }
                    // The list work: item data, delete the action window, rebuild the
                    // list, arm the icons and unblock the exit shortcut. No check, no warning.
                    self.consume_camp_use(&child, flags)?;
                    child.phase = CampUsePhase::Consumed;
                    self.game_mode.menu.items_action = None;
                    self.game_mode.menu.no_exit_shortcut = false;
                    self.game_mode.menu.items_focus = Some(CampItemsFocus::List);
                    self.game_mode.menu.items_view.icons_armed = true;
                    self.refresh_camp_presentations(Some(flags))?;
                    Ok(true)
                }
                CampUsePhase::Cancelled | CampUsePhase::Consumed => Ok(!child.windows_idle()),
                _ => Ok(false),
            }
        })();
        let terminal = matches!(
            child.phase,
            CampUsePhase::Cancelled | CampUsePhase::Consumed
        );
        if terminal && child.windows_idle() {
            if child.phase != CampUsePhase::Consumed {
                self.game_mode.menu.items_focus = Some(CampItemsFocus::Action);
            }
        } else {
            self.game_mode.menu.items_use = Some(child);
        }
        result
    }
    pub fn camp_use_card_presentation(&self, character: u32) -> Option<CampPartyCard> {
        let seed = self.session_seed.as_ref()?;
        let bytes = seed.state.people.get(character)?.prefix();
        let life = CampUseLife::from_prefix(bytes);
        let skill = u16::from(bytes[0x58]);
        Some(CampPartyCard {
            character: character as u16,
            name_words: std::array::from_fn(|i| {
                u16::from_le_bytes(bytes[0x2c + i * 2..0x2e + i * 2].try_into().unwrap())
            }),
            level: bytes[0x25],
            experience_group: (bytes[0x11] >> 1) & 3,
            total_experience: i32::from_le_bytes(bytes[0x50..0x54].try_into().unwrap()),
            hp: life.hp.max(0) as u32,
            max_hp: life.ceiling().max(0) as u32,
            skill: if (1..=39).contains(&skill) { skill } else { 0 },
            skill_rank: bytes[0x59].min(5),
            skill_known: (1..=39).contains(&skill)
                && (0..3).any(|flag| {
                    seed.state
                        .flags
                        .get(1800 + 3 * (u32::from(skill) - 1) + flag)
                }),
            face_variant: bytes[0x77],
            leader: seed.state.config.party_words()[..4]
                .iter()
                .any(|word| *word & 0x10000 != 0 && *word as u16 == character as u16),
            ailment: bytes[0x54],
        })
    }
}

/// The mode the camp hands the hero's item use. Parameter byte 0x15 bits 3..5
/// equal to 4 or 5 is the party form: 2 for target -1, else 1. Otherwise 3, a
/// character pointer, except that a chosen target (not -1) with effect low
/// bits 0x7C sends its packed number and instance as 4; the target -1 arm
/// skips that test.
fn battle_item_use_target_type(mode: u8, effect: u16, target: u32) -> u8 {
    if matches!(mode, 4 | 5) {
        if target == u32::MAX { 2 } else { 1 }
    } else if target != u32::MAX && effect & 0xfff == 0x7c {
        4
    } else {
        3
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_item_use/tests.rs"]
mod tests;
