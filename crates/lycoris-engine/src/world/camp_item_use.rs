//! USA ordinary field Camp item Use. Recovery and removal have different Work
//! owners (409BE0 -> 4076C0 -> 406510); no draw or host timer commits either.
use super::{
    World,
    camp_cursor_layout::{CampCursorLayout, CursorObject, cursor_paf_heap_bytes},
    camp_paf_window::CampPafWindow,
    camp_presentation::CampPartyCard,
    game_mode::{CampCursorPoint, CampItemsFocus, CampSound},
};
use crate::{
    actors::ActorId,
    combat::action::ItemUse,
    flags::EventFlags,
    inventory::{ItemInfo, PersonalInventory},
    personal::PersonalStore,
};
use lycoris_core::sha256::Sha256;
use lycoris_formats::{item_parameters::ItemParameters, paf::Paf};
use std::{io, sync::Arc};

pub const CAMP_USE_CAPACITY: usize = 4;

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}
fn source_digest(bytes: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hash.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryBank {
    Special,
    Normal,
}

/// A compact index alone cannot bind a native four-byte possession row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// Kind6 tactics book: IsCharaValid40B130/SetGetTacticsBook40D120 read
    /// its tactic from parameter+0x18.
    pub fn book_tactic(&self) -> Option<u8> {
        (self.parameter[0x14] >> 4 == 6).then_some(self.parameter[0x18])
    }
    pub fn admitted(&self) -> bool {
        let usage = (self.parameter[0x15] >> 1) & 3;
        if !self.battle && self.book_tactic().is_some() {
            // ActWindow Use407BF0 opens Target for any field-usable non-kind4
            // row. Only SE0x56 (learn tactic) has an owned field writer here.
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
        self.inventory_owner > 0
            && self.inventory_owner < 305
            && !self.battle
            && self.row.raw.item() != 0
            && self.row.raw.quantity() != 0
            && !self.row.raw.equipped()
            && self.parameter[0x14] >> 4 == 7
            && self.effect() == 0x9016
            && matches!(self.mode(), 2 | 4)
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

/// CRadiCampBasic Init411424..14B0 retains a first-positive prefix of four
/// config party words. Its vtable164020+20/+28 returns count and indexed IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
            let slot = usize::from(result.count);
            if result.characters[..slot].contains(&(entry as u32)) {
                return Err(unsupported(
                    "Camp Use duplicate personal provider has no HP lease owner",
                ));
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// USA2E4240..42C0: signed wrapping adds, upper branch before lower branch.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CampUseHpPatch {
    pub character: u32,
    pub before: i32,
    pub after: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampUseApplied {
    pub token: u64,
    pub patches: Vec<CampUseHpPatch>,
    pub first_stack: Option<CampUseInventoryRow>,
}
impl CampUseApplied {
    fn owns(&self, character: Option<u32>) -> bool {
        character.is_none_or(|id| self.patches.iter().any(|p| p.character == id))
    }
    fn validate_hp(&self, people: &PersonalStore) -> io::Result<()> {
        // Preflight every target before restoring even the first target.
        for p in &self.patches {
            let live = people
                .get(p.character)
                .ok_or_else(|| unsupported("Camp Use HP lease owner disappeared"))?;
            if CampUseLife::from_prefix(live.prefix()).hp != p.after {
                return Err(unsupported(format!(
                    "Camp Use HP lease {} was bypassed for personal {}",
                    self.token, p.character
                )));
            }
        }
        Ok(())
    }
    fn rollback(&self, people: &mut PersonalStore) -> io::Result<()> {
        self.validate_hp(people)?;
        for p in &self.patches {
            people.get_mut(p.character).unwrap().prefix_mut()[..4]
                .copy_from_slice(&p.before.to_le_bytes());
        }
        Ok(())
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.token as u32);
        fold((self.token >> 32) as u32);
        fold(self.patches.len() as u32);
        for p in &self.patches {
            fold(p.character);
            fold(p.before as u32);
            fold(p.after as u32);
        }
        fold(u32::from(self.first_stack.is_some()));
        if let Some(row) = self.first_stack {
            row.fold_digest(fold);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    RolledBack,
    Cancelled,
}

/// Only immutable, source-qualified tracks are retained here. No later global
/// cache is consulted when a checkpoint restores this child.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CampUseGeometry {
    digest: [u8; 32],
    tracks: Vec<(u16, Arc<Paf>)>,
    anchor_alias: i16,
    card_alias: i16,
    ask_alias: i16,
    fx_alias: i16,
    enemy_alias: i16,
}
impl CampUseGeometry {
    fn load(layout: &CampCursorLayout, book: bool, warning: bool) -> io::Result<Self> {
        Self::load_context(layout, false, book, warning)
    }
    fn load_context(
        layout: &CampCursorLayout,
        battle: bool,
        book: bool,
        warning: bool,
    ) -> io::Result<Self> {
        let mut tracks = Vec::new();
        for id in [250, 252, 254, 256, 258, 260, 262, 136, 92, 94, 458]
            .into_iter()
            .chain(
                battle
                    .then_some([490, 492, 494, 496, 498])
                    .into_iter()
                    .flatten(),
            )
            // CCampOrderGetWindow: Setup0x1CC, entry0x1CE, exit0x1D0.
            .chain(book.then_some([460, 462, 464]).into_iter().flatten())
            .chain(warning.then_some([758, 760]).into_iter().flatten())
        {
            let source = layout
                .use_member(id)
                .ok_or_else(|| unsupported(format!("Camp Use source PAF5/{id} is unavailable")))?;
            if source.attribute != 0 || source.duration == u16::MAX {
                return Err(unsupported(format!(
                    "Camp Use source PAF5/{id} lifecycle is unowned"
                )));
            }
            tracks.push((id, source));
        }
        Ok(Self {
            digest: *layout.source_digest(),
            tracks,
            anchor_alias: layout.use_alias(250, true),
            card_alias: layout.use_alias(252, true),
            ask_alias: layout.use_alias(136, true),
            fx_alias: layout.use_alias(458, true),
            enemy_alias: layout.use_alias(490, true),
        })
    }
    fn member(&self, id: u16) -> Arc<Paf> {
        self.tracks
            .iter()
            .find(|(n, _)| *n == id)
            .unwrap()
            .1
            .clone()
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampUseTargetCard {
    pub character: u32,
    pub eligible: bool,
    pub admitted_life: CampUseLife,
    pub before_life: Option<CampUseLife>,
    pub after_life: Option<CampUseLife>,
    pub presentation: Option<CampPartyCard>,
    /// Only the recovery output bit0x10 is admitted, distinct from life+0x54.
    pub feedback: u8,
    pub window: CampPafWindow,
}

/// Native battle target rows are retained independently of persistent cards.
/// Enemy uses numberFFFFFFFF; its actual number supplies the dynamic label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattleCampTarget {
    pub actor: Option<ActorId>,
    pub character: u32,
    pub instance: u16,
    pub model_variant: u8,
    pub enemy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampUseLastAsk {
    pub yes: bool,
    pub result: u8,
    pub entry_clock_bits: u32,
    pub window: CampPafWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    pub applied: Option<CampUseApplied>,
    pub effect_timer_bits: u32,
    pub return_timer_bits: u32,
    pub result: u8,
    pub input_release: bool,
    /// Kind6 PlayUseEffect40CFE0's CCampOrderGetWindow (tactic acquired).
    pub order_get: Option<CampPafWindow>,
    /// DeleteEffect cleared the card's pointer; the window only exits now.
    pub order_get_deleted: bool,
    /// CreateWarningWindow409770's CCampItemWarningWindow and its camp
    /// message; None once DeleteWarningWindow409730 starts its exit.
    pub warning: Option<(u16, CampPafWindow)>,
    pub warning_exit: Option<CampPafWindow>,
    geometry: CampUseGeometry,
}
/// CreateWarningWindow409770's camp message for an invalid target.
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
        let geometry = CampUseGeometry::load_context(layout, true, false, false)?;
        let all = matches!(selection.mode(), 4 | 5);
        let direct_ask = selection.effect() & 0xfff == 0x7a;
        if direct_ask {
            targets.clear();
        }
        if !direct_ask && targets.is_empty() {
            return Err(unsupported("battle Camp Use has no native target rows"));
        }
        let mut cards = Vec::new();
        let mut battle_targets = Vec::new();
        for (target, life, presentation, eligible) in targets {
            let setup = if target.enemy { 490 } else { 252 };
            let mut window = CampPafWindow::with_setup(setup, geometry.member(setup), sync)
                .ok_or_else(|| unsupported("battle Camp Use card Setup is absent"))?;
            let entry = if target.enemy {
                492
            } else if eligible {
                254
            } else {
                256
            };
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
            });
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
            phase: if direct_ask {
                CampUsePhase::Asking
            } else {
                CampUsePhase::Selecting
            },
            ask,
            applied: None,
            effect_timer_bits: 0,
            return_timer_bits: 0,
            result: 0,
            input_release: true,
            order_get: None,
            order_get_deleted: false,
            warning: None,
            warning_exit: None,
            geometry,
        })
    }
    fn new(
        selection: CampUseSelection,
        token: u64,
        provider: CampUseProvider,
        people: &PersonalStore,
        layout: &CampCursorLayout,
        book_valid: bool,
        sync: f32,
    ) -> io::Result<Self> {
        if !selection.admitted() || token == 0 || provider.count == 0 {
            return Err(unsupported(
                "Camp Use source kind/effect/mode/provider is outside ordinary field9016",
            ));
        }
        let book = selection.book_tactic().is_some();
        let geometry = CampUseGeometry::load(layout, book, warning_message(&selection).is_some())?;
        // Init40BB60: kind6 builds one card for the current character at
        // object1 (anchor slot0), valid per IsCharaValid's tactic flag.
        let targets = if book {
            vec![selection.inventory_owner]
        } else {
            provider.entries().to_vec()
        };
        let mut cards = Vec::new();
        for (slot, &character) in targets.iter().enumerate() {
            let life = CampUseLife::from_prefix(
                people
                    .get(character)
                    .ok_or_else(|| unsupported("Camp Use target life data is absent"))?
                    .prefix(),
            );
            let mut window = CampPafWindow::with_setup(252, geometry.member(252), sync)
                .ok_or_else(|| unsupported("Camp Use card Setup lifecycle is absent"))?;
            let eligible = if book { book_valid } else { life.eligible() };
            let entry = if eligible { 254 } else { 256 };
            if !window.play(entry, geometry.member(entry), true, sync) {
                return Err(unsupported("Camp Use card entry lifecycle is absent"));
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
            // The FX anchor is native object22, independently qualified.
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
            });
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
            applied: None,
            effect_timer_bits: 0,
            return_timer_bits: 0,
            result: 0,
            input_release: true,
            order_get: None,
            order_get_deleted: false,
            warning: None,
            warning_exit: None,
            geometry,
        })
    }
    pub fn effect_timer(&self) -> f32 {
        f32::from_bits(self.effect_timer_bits)
    }
    pub fn return_timer(&self) -> f32 {
        f32::from_bits(self.return_timer_bits)
    }
    pub fn has_hp_lease(&self) -> bool {
        self.applied.is_some()
            && !matches!(
                self.phase,
                CampUsePhase::Consumed | CampUsePhase::RolledBack
            )
    }
    fn windows_idle(&self) -> bool {
        self.cards.iter().all(|card| card.window.idle())
            && self.ask.as_ref().is_none_or(|ask| ask.window.idle())
            && self.order_get.as_ref().is_none_or(CampPafWindow::idle)
            && self.warning.is_none()
            && self.warning_exit.as_ref().is_none_or(CampPafWindow::idle)
    }
    /// DeleteWarningWindow409730: the window's DeleteThis409390 replays0x2F8
    /// as its exit; the owner forgets it immediately.
    fn delete_warning(&mut self, sync: f32) {
        if let Some((_, mut window)) = self.warning.take() {
            window.play_exit(760, self.geometry.member(760), sync);
            self.warning_exit = Some(window);
        }
    }
    /// OrderGet DeleteThis40DF90: PlayExitAnim(0x1D0). Card DeleteEffect
    /// 40CE70 issues it once and forgets the child.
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
            // Native enemy class constructor stores its translation as0,0.
            return Some([0, 0]);
        }
        self.geometry.anchor(slot, wide)
    }
    pub fn enemy_alias(&self, wide: bool) -> i16 {
        if wide { self.geometry.enemy_alias } else { 0 }
    }
    fn exit_cards(&mut self, sync: f32) {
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
    pub fn fx_pose(&self) -> Option<Paf> {
        // Kind6 PlayUseEffect creates OrderGet instead of the recovery FX.
        (self.phase == CampUsePhase::EffectVisible && self.selection.book_tactic().is_none()).then(
            || {
                self.geometry
                    .member(458)
                    .evaluate(self.effect_timer(), [0, 0])
                    .snapshot()
            },
        )
    }
    pub fn fx_anchor(&self, slot: usize, wide: bool) -> Option<[i16; 2]> {
        let anchor = self.card_anchor(slot, wide)?;
        let local = self
            .cards
            .get(slot)?
            .window
            .pose()
            .evaluate(0.0, [0, 0])
            .primitives
            .get(21)?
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
                // Card OnPush40D620: a shown warning takes Cross/Circle and is
                // dismissed without a sound.
                if self.warning.is_some() {
                    if pressed & (crate::pad::CROSS | crate::pad::CIRCLE) != 0 {
                        self.delete_warning(sync);
                    }
                    return None;
                }
                if pressed & crate::pad::CIRCLE != 0 {
                    self.result = 1;
                    self.phase = CampUsePhase::Cancelled;
                    self.exit_cards(sync);
                    return Some(CampSound::Cancel);
                }
                if self.cards.iter().any(|card| !card.window.idle()) {
                    return None;
                }
                if self.ask.as_ref().is_some_and(|ask| !ask.window.idle()) {
                    return None;
                }
                if pressed & crate::pad::CROSS != 0 {
                    let valid = if self.all {
                        self.cards.iter().any(|card| card.eligible)
                    } else {
                        self.cards[usize::from(self.selected)].eligible
                    };
                    if !valid {
                        // CreateWarningWindow409770: kind6 shows0x36 (already
                        // learned), mode1 shows0x37; other rows only warn.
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
                    // TargetOnPush40A42C writes child+E8=0; Init4086F4
                    // selects userdata1 (Yes). Count's separate default differs.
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
                if !self.all
                    && directions
                        & (crate::pad::UP | crate::pad::DOWN | crate::pad::LEFT | crate::pad::RIGHT)
                        != 0
                {
                    let old = usize::from(self.selected);
                    let count = self.cards.len();
                    let enemy = self.battle_targets.iter().position(|target| target.enemy);
                    let next = if directions & crate::pad::RIGHT != 0
                        && let Some(enemy) = enemy.filter(|&enemy| enemy != old)
                    {
                        enemy
                    } else if directions & crate::pad::LEFT != 0 && enemy == Some(old) {
                        0
                    } else if directions & crate::pad::DOWN != 0 {
                        (old + 1) % count
                    } else if directions & crate::pad::UP != 0 {
                        (old + count - 1) % count
                    } else {
                        old
                    };
                    if next != old {
                        let old_id = if self
                            .battle_targets
                            .get(old)
                            .is_some_and(|target| target.enemy)
                        {
                            498
                        } else {
                            262
                        };
                        let next_id = if self
                            .battle_targets
                            .get(next)
                            .is_some_and(|target| target.enemy)
                        {
                            496
                        } else {
                            260
                        };
                        self.cards[old].window.play(
                            old_id,
                            self.geometry.member(old_id),
                            true,
                            sync,
                        );
                        self.cards[next].window.play(
                            next_id,
                            self.geometry.member(next_id),
                            true,
                            sync,
                        );
                        self.selected = next as u8;
                        return Some(CampSound::Cursor);
                    }
                }
            }
            CampUsePhase::Asking => {
                let ask = self.ask.as_mut()?;
                if !ask.window.idle() || f32::from_bits(ask.entry_clock_bits) < 9.0 {
                    return None;
                }
                if pressed & crate::pad::CIRCLE != 0 || pressed & crate::pad::CROSS != 0 {
                    let yes = pressed & crate::pad::CIRCLE == 0 && ask.yes;
                    ask.result = if yes { 2 } else { 1 };
                    self.phase = CampUsePhase::AskResult;
                    self.input_release = true;
                    // LastAsk OnPush408390: Cross on Yes calls the camp
                    // listener's vt1C, CRadiCampBasic::SetNoExitShortCat
                    // (true), not a sound; Cross on No plays OK and Circle
                    // Cancel. The use effect owns the field recovery sound.
                    return if yes {
                        None
                    } else if pressed & crate::pad::CIRCLE != 0 {
                        Some(CampSound::Cancel)
                    } else {
                        Some(CampSound::Ok)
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
                if pressed & crate::pad::CROSS != 0 && self.selection.book_tactic().is_some() {
                    // Work409EAC/409F88: kind6 calls DeleteEffect, then ends.
                    self.delete_order_get(sync);
                    self.phase = CampUsePhase::TargetDone;
                    self.result = 2;
                } else if pressed & crate::pad::CROSS != 0 {
                    // Native Work's skip clears presentation and starts return;
                    // it never calls ItemConsumeEffect a second time.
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
    fn advance_effect(&mut self, sync: f32) {
        if self.phase == CampUsePhase::EffectVisible {
            self.effect_timer_bits = (self.effect_timer() + sync.max(0.0)).to_bits();
            if self.effect_timer() > 16.0 {
                self.end_effect();
            }
        }
        if self.phase == CampUsePhase::ReturnVisible && self.selection.book_tactic().is_some() {
            // Work40A128: kind6 holds OrderGet until600, DeleteEffect, then
            // finishes after610.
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
            + self.applied.as_ref().map_or(0, |applied| {
                applied.patches.capacity() * std::mem::size_of::<CampUseHpPatch>()
            })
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
            + self.geometry.retained_bytes()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.selection.fold_digest(fold);
        fold(self.token as u32);
        fold((self.token >> 32) as u32);
        self.provider.fold_digest(fold);
        fold(u32::from(self.selected));
        fold(u32::from(self.all));
        fold(self.phase as u32);
        fold(self.effect_timer_bits);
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
        fold(u32::from(self.applied.is_some()));
        if let Some(applied) = &self.applied {
            applied.fold_digest(fold);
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
            // Native411448 uses lhu, not lw: upper-word leader metadata is
            // deliberately excluded before the signed-positive test411470.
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
            .ok_or_else(|| unsupported("Camp Use action has no source selection receipt"))?;
        if !self.camp_use_selection_live(selection, flags) {
            return Err(unsupported(
                "Camp Use action source/context changed before target admission",
            ));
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
            return Err(unsupported("Camp Use field lifecycle manager is unowned"));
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
            .ok_or_else(|| unsupported("Camp Use transaction sequence exhausted"))?;
        // IsCharaValid40B130: a tactic below0x32 that is not yet learned.
        let book_valid = selection
            .book_tactic()
            .is_some_and(|id| id < 0x32 && !flags.get(0x3b6 + u32::from(id)));
        let mut child = CampItemUse::new(
            selection,
            token,
            provider,
            &self.session_seed.as_ref().unwrap().state.people,
            layout,
            book_valid,
            sync,
        )?;
        for card in &mut child.cards {
            card.presentation = self.camp_use_card_presentation(card.character);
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

    /// USA40ABD0 selects the first same-team instance. HP ceiling and ailment
    /// checks belong only to field IsItemUsed; battle asks native IsLive.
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
            .ok_or_else(|| unsupported("battle Camp Use native party provider is absent"))?;
        let orders = self
            .battle
            .runtime
            .as_ref()
            .ok_or_else(|| unsupported("battle Camp Use native order owner is absent"))?
            .setup()
            .orders();
        let mut targets = Vec::new();
        // Native40B6C8 indexes its provider by the number of admitted order
        // rows, and repeats the source provider count as its outer loop bound.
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
            // Native enemy window has no party card life/face owner.
            targets.push((
                BattleCampTarget {
                    actor: Some(target.actor),
                    character: target.order.character,
                    instance: target.order.instance as u16,
                    model_variant: target.order.flags.model_variant(),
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
        let Some(hero) = self.battle_camp_hero() else {
            return Ok(());
        };
        let selected = child
            .cards
            .get(usize::from(child.selected))
            // ItemConsumeEffect409A08 uses number0 when no target window.
            .map_or(0, |card| card.character);
        let mut item = ItemUse {
            number: u32::from(child.selection.row.raw.item()),
            target_type: 3,
            motion_variant: 0,
            target: None,
            revive_identity: None,
        };
        if matches!(child.selection.mode(), 4 | 5) {
            item.target_type = if selected == u32::MAX { 2 } else { 1 };
        } else {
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
                    .ok_or_else(|| unsupported("battle Camp Use native order owner is absent"))?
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
            if child.selection.effect() & 0xfff == 0x7c {
                item.target_type = 4;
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
    fn apply_camp_use_recovery(
        &mut self,
        child: &mut CampItemUse,
        flags: &EventFlags,
    ) -> io::Result<()> {
        if child.applied.is_some() {
            return Ok(());
        }
        if !self.camp_use_selection_live(child.selection, flags) {
            return Err(unsupported(
                "Camp Use source/context changed before recovery",
            ));
        }
        self.require_field_effect_context()?;
        if self.game_mode.menu.items_use_provider != Some(child.provider) {
            return Err(unsupported("Camp Use retained provider owner changed"));
        }
        let targets = if child.all {
            child.provider.entries().to_vec()
        } else {
            vec![child.cards[usize::from(child.selected)].character]
        };
        let seed = self.session_seed.as_ref().unwrap();
        let manager = self
            .special_effects
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use field manager disappeared"))?;
        let patches = manager.prepare_camp_recovery_9016(
            &seed.state.people,
            &targets,
            child.selection.amount(),
        )?;
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let inventory = &seed
            .state
            .people
            .get(child.selection.inventory_owner)
            .unwrap()
            .inventory;
        let first_stack = if child.selection.consumes() {
            let (index, _) = inventory
                .search(u32::from(child.selection.row.raw.item()), 0)
                .ok_or_else(|| unsupported("Camp Use first native matching stack is absent"))?;
            let row = CampUseInventoryRow::capture(inventory, index as u8).unwrap();
            let mut staged = inventory.clone();
            if staged.set_possession_item(&table, u32::from(child.selection.row.raw.item()), -1)?
                != 0
            {
                return Err(unsupported("Camp Use native count1 removal cannot commit"));
            }
            Some(row)
        } else {
            None
        };
        let applied = CampUseApplied {
            token: child.token,
            patches,
            first_stack,
        };
        // All personal, inventory and cleanup validation is complete. Publish
        // only HP, preserving status+54 and every unrelated prefix/manager byte.
        let people = &mut self.session_seed.as_mut().unwrap().state.people;
        for patch in &applied.patches {
            let card = child
                .cards
                .iter_mut()
                .find(|card| card.character == patch.character)
                .unwrap();
            card.before_life = Some(CampUseLife::from_prefix(
                people.get(patch.character).unwrap().prefix(),
            ));
            people.get_mut(patch.character).unwrap().prefix_mut()[..4]
                .copy_from_slice(&patch.after.to_le_bytes());
            card.after_life = Some(CampUseLife::from_prefix(
                people.get(patch.character).unwrap().prefix(),
            ));
            card.feedback = 0x10;
        }
        child.applied = Some(applied);
        child.phase = CampUsePhase::EffectVisible;
        for card in &mut child.cards {
            card.presentation = self.camp_use_card_presentation(card.character);
        }
        child.effect_timer_bits = 0;
        child.return_timer_bits = 0;
        self.play_camp_sound(CampSound::UseItem);
        Ok(())
    }
    /// Work409CE0 kind6: SetGetTacticsBook, ItemConsumeEffect, then
    /// PlayUseEffect40D090 opens CCampOrderGetWindow (Setup0x1CC, entry0x1CE).
    /// SE0x56's flag write is committed with consumption, so a refused
    /// consumption leaves no tactic learned and needs no flag rollback.
    fn apply_camp_use_book(
        &mut self,
        child: &mut CampItemUse,
        flags: &EventFlags,
        sync: f32,
    ) -> io::Result<()> {
        if child.applied.is_some() {
            return Ok(());
        }
        if !self.camp_use_selection_live(child.selection, flags) {
            return Err(unsupported("Camp Use book source/context changed"));
        }
        self.require_field_effect_context()?;
        if self.game_mode.menu.items_use_provider != Some(child.provider) {
            return Err(unsupported("Camp Use retained provider owner changed"));
        }
        let seed = self.session_seed.as_ref().unwrap();
        let first_stack = if child.selection.consumes() {
            let inventory = &seed
                .state
                .people
                .get(child.selection.inventory_owner)
                .ok_or_else(|| unsupported("Camp Use inventory owner disappeared"))?
                .inventory;
            let (index, _) = inventory
                .search(u32::from(child.selection.row.raw.item()), 0)
                .ok_or_else(|| unsupported("Camp Use first native matching stack is absent"))?;
            CampUseInventoryRow::capture(inventory, index as u8)
        } else {
            None
        };
        let mut window = CampPafWindow::with_setup(460, child.geometry.member(460), sync)
            .ok_or_else(|| unsupported("Camp Use OrderGet Setup lifecycle is absent"))?;
        if !window.play(462, child.geometry.member(462), true, sync) {
            return Err(unsupported("Camp Use OrderGet entry lifecycle is absent"));
        }
        child.order_get = Some(window);
        child.order_get_deleted = false;
        child.applied = Some(CampUseApplied {
            token: child.token,
            patches: Vec::new(),
            first_stack,
        });
        child.phase = CampUsePhase::EffectVisible;
        child.effect_timer_bits = 0;
        child.return_timer_bits = 0;
        self.play_camp_sound(CampSound::UseItem);
        Ok(())
    }
    fn rollback_camp_use(&mut self, child: &mut CampItemUse) -> io::Result<()> {
        if !child.has_hp_lease() {
            return Ok(());
        }
        child.applied.as_ref().unwrap().rollback(
            &mut self
                .session_seed
                .as_mut()
                .ok_or_else(|| unsupported("Camp Use persistent HP owner disappeared"))?
                .state
                .people,
        )?;
        child.phase = CampUsePhase::RolledBack;
        child.result = 1;
        child.ask = None;
        for card in &mut child.cards {
            card.feedback = 0;
            card.after_life = None;
            card.presentation = self.camp_use_card_presentation(card.character);
        }
        Ok(())
    }
    fn consume_camp_use(
        &mut self,
        child: &mut CampItemUse,
        flags: &mut EventFlags,
    ) -> io::Result<bool> {
        if child.phase != CampUsePhase::ConsumePending {
            return Ok(child.phase == CampUsePhase::Consumed);
        }
        let applied = child
            .applied
            .as_ref()
            .ok_or_else(|| unsupported("Camp Use list result4 has no applied transaction"))?;
        applied.validate_hp(
            &self
                .session_seed
                .as_ref()
                .ok_or_else(|| unsupported("Camp Use persistent HP owner disappeared"))?
                .state
                .people,
        )?;
        let live = self.camp_use_selection_live(child.selection, flags)
            && self.require_field_effect_context().is_ok()
            && self
                .special_effects
                .as_ref()
                .is_some_and(|manager| manager.equipment_owned)
            && self.game_mode.menu.items_use_provider == Some(child.provider);
        let inventory = &self
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(child.selection.inventory_owner)
            .ok_or_else(|| unsupported("Camp Use inventory owner disappeared"))?
            .inventory;
        let first_live = if child.selection.consumes() {
            inventory
                .search(u32::from(child.selection.row.raw.item()), 0)
                .and_then(|(index, _)| CampUseInventoryRow::capture(inventory, index as u8))
                == applied.first_stack
        } else {
            true
        };
        if !live || !first_live {
            self.rollback_camp_use(child)?;
            return Ok(false);
        }
        let mut current_inventory = inventory.clone();
        if child.selection.consumes() {
            let bytes = &self
                .session_seed
                .as_ref()
                .unwrap()
                .resources
                .item_parameters;
            let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
            if current_inventory.set_possession_item(
                &table,
                u32::from(child.selection.row.raw.item()),
                -1,
            )? != 0
            {
                self.rollback_camp_use(child)?;
                return Ok(false);
            }
        }
        let seed = self.session_seed.as_mut().unwrap();
        seed.state
            .people
            .get_mut(child.selection.inventory_owner)
            .unwrap()
            .inventory = current_inventory;
        // ItemConsumeEffect409A30 -> ExecuteSpecialEffect_Main SE0x56: group9,
        // field only, value(+8)<0x32 sets config flag0x3B6+value.
        if child.selection.book_tactic().is_some() {
            let value = child.selection.amount();
            if child.selection.effect() >> 12 == 9 && !flags.get(220) && (0..0x32).contains(&value)
            {
                flags.set(0x3b6 + value as u32, true);
            }
        }
        flags.set(437, false);
        seed.state
            .update_script_domains(flags, seed.state.global_values);
        child.phase = CampUsePhase::Consumed;
        Ok(true)
    }
    /// Guards concrete HP/owner writers before they run. Cancellation owns all
    /// undo first, then releases the lease; equality alone never proves ABA.
    pub(crate) fn require_camp_use_write_access(
        &mut self,
        character: Option<u32>,
        domain: &str,
    ) -> io::Result<()> {
        let conflict = self.game_mode.menu.items_use.as_ref().is_some_and(|child| {
            child.has_hp_lease()
                && child
                    .applied
                    .as_ref()
                    .is_some_and(|applied| applied.owns(character))
        });
        if !conflict {
            return Ok(());
        }
        let mut child = self.game_mode.menu.items_use.take().unwrap();
        let result = self
            .rollback_camp_use(&mut child)
            .map_err(|error| unsupported(format!("{domain}: {error}")));
        self.game_mode.menu.items_use = Some(child);
        if result.is_ok() {
            self.game_mode.menu.items_focus = Some(CampItemsFocus::Action);
        }
        result
    }
    /// Teardown/export callers must resolve pending recovery before discarding
    /// the GameMode owner. Guarded cancellation restores only leased HP. An
    /// externally bypassed HP lease refuses without overwriting or dropping it.
    pub fn cancel_camp_item_use_for_owner_change(&mut self, domain: &str) -> io::Result<()> {
        self.require_camp_use_write_access(None, domain)?;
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
        if let Some(sound) = self
            .game_mode
            .menu
            .items_use
            .as_mut()
            .and_then(|child| child.input(pad.held, pad.pressed, directions, sync))
        {
            self.play_camp_sound(sound);
        }
    }
    /// At most one old child result crosses a Work boundary in one Run.
    pub(crate) fn advance_camp_item_use(
        &mut self,
        flags: &mut EventFlags,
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
                            // Battle Work DeleteThis(false) bypasses recovery
                            // display timers. Consumption stays with Action.
                            child.phase = CampUsePhase::TargetDone;
                            child.result = 2;
                            child.exit_cards(sync);
                        } else if child.selection.book_tactic().is_some() {
                            self.apply_camp_use_book(&mut child, flags, sync)?;
                        } else {
                            self.apply_camp_use_recovery(&mut child, flags)?;
                        }
                    } else {
                        if child.selection.battle && child.selection.effect() & 0xfff == 0x7a {
                            child.phase = CampUsePhase::Cancelled;
                            child.result = 1;
                        } else {
                            child.phase = CampUsePhase::Selecting;
                        }
                    }
                    // Target Work consumes completed LastAsk before DeleteThis
                    // starts94. Recovery does not wait for its retirement.
                    child.ask.as_mut().unwrap().window.play_exit(
                        94,
                        child.geometry.member(94),
                        sync,
                    );
                    Ok(true)
                }
                CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible => {
                    child.advance_effect(sync);
                    Ok(false)
                }
                CampUsePhase::TargetDone | CampUsePhase::ActionResultPending => {
                    // ActionWork4077B0..40786C: Use maps Target result2 to
                    // result4/count1, marks Action done and deletes Target.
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
                        // SetItemData405C90 flags220 branch calls DirectEnd;
                        // it does not remove the possession row.
                        flags.set(437, false);
                        if let Some(seed) = self.session_seed.as_mut() {
                            seed.state.flags.set(437, false);
                        }
                        self.game_mode.menu.request = Some(super::game_mode::CampRequest::Exit);
                        self.game_mode.menu.items_action = None;
                        child.phase = CampUsePhase::Consumed;
                        return Ok(true);
                    }
                    let consumed = self.consume_camp_use(&mut child, flags)?;
                    if consumed {
                        self.game_mode.menu.items_action = None;
                        self.game_mode.menu.items_focus = Some(CampItemsFocus::List);
                        self.game_mode.menu.items_view.icons_armed = true;
                        self.refresh_camp_presentations(Some(flags))?;
                    } else {
                        self.game_mode.menu.items_focus = Some(CampItemsFocus::Action);
                        self.play_camp_sound(CampSound::Warning);
                    }
                    Ok(true)
                }
                CampUsePhase::Cancelled | CampUsePhase::RolledBack | CampUsePhase::Consumed => {
                    Ok(!child.windows_idle())
                }
                _ => Ok(false),
            }
        })();
        let terminal = matches!(
            child.phase,
            CampUsePhase::Cancelled | CampUsePhase::RolledBack | CampUsePhase::Consumed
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

#[cfg(test)]
#[path = "../../tests/unit/world/camp_item_use/tests.rs"]
mod tests;
