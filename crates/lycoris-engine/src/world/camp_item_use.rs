//! USA ordinary field Camp item Use. Recovery and removal have different Work
//! owners (409BE0 -> 4076C0 -> 406510); no draw or host timer commits either.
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

/// PartyStatus+158 (GetEffectCheck413F90) bits read by PlayUseEffect40CFE0:
/// 0x10/0x20 SetEffect(object22), byte1 0x04 SetEffect(object6).
pub const FEEDBACK_HP: u16 = 0x10;
pub const FEEDBACK_MAX_HP: u16 = 0x20;
pub const FEEDBACK_CURE: u16 = 0x400;

/// Item words whose field ExecuteSpecialEffect_Main2E02F0 writer is owned.
/// Word0 is skipped by ItemConsumeEffect409A3C; low0 dispatches to 2E43E0,
/// which returns before any write or Abort tail.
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

/// IsItemUsed's 41A8C0 rows after 40B028..40B048 patch in the signed
/// +14/+18/+1C/+20 halfwords and the cap/base words.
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

/// USA IsItemUsed40ABD0, field branch (flag220 clear). `current` is the
/// config+830 character's life (40AE30); either record absent refuses.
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
    // 40AF28: the current character's life+24 is the Volty gauge.
    if effect == 0x5c && !(full && current[0x24] == 100) {
        return true;
    }
    // 41A860 pairs ailment1..9 with cure0A..12; 0x13 cures any ailment.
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

/// Work409DC0: GetEffectType1 plays CampSound vt+1C (grow), else vt+18.
fn use_sound(selection: &CampUseSelection) -> CampSound {
    if selection.grow() {
        CampSound::GrowItem
    } else {
        CampSound::UseItem
    }
}

/// 2E1860..2E19B8: signed halfword add, >=1000 stores 999, <0 stores 0.
fn raise_stat(prefix: &mut [u8; 0x84], offset: usize, amount: i32) {
    let value = stat16(prefix, offset).wrapping_add(amount);
    let value = if value >= 1000 { 999 } else { value.max(0) };
    prefix[offset..offset + 2].copy_from_slice(&(value as i16).to_le_bytes());
}

impl SpecialEffectCollection {
    /// ExecuteSpecialEffect_Main2E02F0 for one ItemConsumeEffect409A50
    /// parameter (group9, instance0, flag220 clear). Callers stage state and
    /// manager; 0x16 stays with its HP lease owner. Returns the +158 bits.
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
                // 2E06D0/2E07D0: Abort ailment(s) in 0/9/B/E, set byte1 0x04,
                // and byte0 0x01 when GetTgetQueer(+54) changed.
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
                // 2E0FA0..2E11FC: percent of the clamped ceiling, signed /100.
                feedback |= FEEDBACK_HP;
                if let Some(person) = state.people.get_mut(target) {
                    let life = CampUseLife::from_prefix(person.prefix());
                    let hp = life.recover(amount.wrapping_mul(life.ceiling()) / 100);
                    person.prefix_mut()[..4].copy_from_slice(&hp.to_le_bytes());
                }
            }
            0x5c => {
                // 2E2A70: nested group|0x17, then Volty(+24) of hero1 when the
                // target joins the party (IsJoinParty277070), else the target.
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
                // 2E16A0: grow family. 0x34 draws Random(open stats), or
                // Random(5)+0x2C when none is below 999; 0x2D/0x32 write nothing.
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
                            // 2E19E0..2E1AB4: base+amount capped by +C, then HP
                            // lowered to the new ceiling or raised from negative.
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
                // 2E1D30 tests only group9: AutoCureHP2 is created with
                // Init2E5170's flag220-clear FLT_MAX (2E51A4), gets no BtlStart
                // (2E45C8..2E45D8), and Run2E86F0 returns 1 outside battle,
                // so its base Finish2E4770 leaves no field writer behind.
            }
            _ => return Err(fail("writer is unowned here")),
        }
        // 2E43E8..2E4474: group9 aborts the dispatched low in 0/1/9/B.
        self.replace_field_categories(state, target, 0x9000 | u32::from(low))?;
        Ok(feedback)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InventoryBank {
    Special,
    Normal,
}

/// A compact index alone cannot bind a native four-byte possession row.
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
    /// PartyStatus Init40B4C4 retains this mode as +118 (GetEffectType):
    /// mode1 is the grow family (Work409DC0 sound, GetEffectID40CF90 FX).
    pub fn grow(&self) -> bool {
        self.mode() == 1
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
        // ActWindow OnPush407D40: any field-usable row except kind4 (read,
        // 407E60 fade) opens PartyStatus. Its Init/Work are effect-generic;
        // only effects whose field SE writer is owned here are admitted.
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

/// CRadiCampBasic Init411424..14B0 retains a first-positive prefix of four
/// config party words. Its vtable164020+20/+28 returns count and indexed IDs.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseHpPatch {
    pub character: u32,
    pub before: i32,
    pub after: i32,
}

/// Non-0x16 field writers lease each whole personal prefix they changed.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUsePersonPatch {
    pub character: u32,
    #[serde_as(as = "[_; 0x84]")]
    pub before: [u8; 0x84],
    #[serde_as(as = "[_; 0x84]")]
    pub after: [u8; 0x84],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseApplied {
    pub token: u64,
    pub patches: Vec<CampUseHpPatch>,
    pub people: Vec<CampUsePersonPatch>,
    /// Field manager [before, after] when an Abort/Finish changed it.
    pub manager: Option<Box<[SpecialEffectCollection; 2]>>,
    pub first_stack: Option<CampUseInventoryRow>,
}
impl CampUseApplied {
    fn owns(&self, character: Option<u32>) -> bool {
        character.is_none_or(|id| {
            self.patches.iter().any(|p| p.character == id)
                || self.people.iter().any(|p| p.character == id)
        })
    }
    fn validate(
        &self,
        people: &PersonalStore,
        manager: Option<&SpecialEffectCollection>,
    ) -> io::Result<()> {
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
        for p in &self.people {
            let live = people
                .get(p.character)
                .ok_or_else(|| unsupported("Camp Use personal lease owner disappeared"))?;
            if live.prefix() != &p.after {
                return Err(unsupported(format!(
                    "Camp Use personal lease {} was bypassed for personal {}",
                    self.token, p.character
                )));
            }
        }
        if let Some(pair) = &self.manager
            && manager != Some(&pair[1])
        {
            return Err(unsupported(format!(
                "Camp Use field manager lease {} was bypassed",
                self.token
            )));
        }
        Ok(())
    }
    fn rollback(
        &self,
        people: &mut PersonalStore,
        manager: &mut Option<SpecialEffectCollection>,
    ) -> io::Result<()> {
        self.validate(people, manager.as_ref())?;
        for p in &self.patches {
            people.get_mut(p.character).unwrap().prefix_mut()[..4]
                .copy_from_slice(&p.before.to_le_bytes());
        }
        for p in &self.people {
            people
                .get_mut(p.character)
                .unwrap()
                .prefix_mut()
                .copy_from_slice(&p.before);
        }
        if let Some(pair) = &self.manager {
            *manager = Some(pair[0].clone());
        }
        Ok(())
    }
    fn retained_bytes(&self) -> usize {
        self.patches.capacity() * std::mem::size_of::<CampUseHpPatch>()
            + self.people.capacity() * std::mem::size_of::<CampUsePersonPatch>()
            + self.manager.as_ref().map_or(0, |pair| {
                std::mem::size_of::<[SpecialEffectCollection; 2]>()
                    + pair[0].retained_bytes()
                    + pair[1].retained_bytes()
            })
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
        fold(self.people.len() as u32);
        for p in &self.people {
            fold(p.character);
            for word in p.before.chunks_exact(4).chain(p.after.chunks_exact(4)) {
                fold(u32::from_le_bytes(word.try_into().unwrap()));
            }
        }
        fold(u32::from(self.manager.is_some()));
        if let Some(pair) = &self.manager {
            for manager in pair.iter() {
                let mut hash = Digest::new();
                manager.fold_digest(&mut hash);
                for word in hash.finish().chunks_exact(4) {
                    fold(u32::from_le_bytes(word.try_into().unwrap()));
                }
            }
        }
        fold(u32::from(self.first_stack.is_some()));
        if let Some(row) = self.first_stack {
            row.fold_digest(fold);
        }
    }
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
    RolledBack,
    Cancelled,
}

/// Only immutable, source-qualified tracks are retained here. No later global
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
        for id in [250, 252, 254, 256, 258, 260, 262, 136, 92, 94, 458]
            .into_iter()
            .chain(
                battle
                    .then_some([490, 492, 494, 496, 498])
                    .into_iter()
                    .flatten(),
            )
            // GetEffectID40CF90: GetEffectType1 plays PAF0x1C8, not 0x1CA.
            // Init40BA40 adds CCampChrAbilityWindow: Setup0x1C2, entry0x1C4,
            // exit0x1C6 (DeleteThis40C610).
            .chain(grow.then_some([456, 450, 452, 454]).into_iter().flatten())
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
            // The alias of the GetEffectID member this child plays.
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
    /// PartyStatus+158 bits for a card PlayUseEffect40CFE0 ran on (all
    /// cards in mode4, else the selected one), distinct from life+0x54.
    pub feedback: u16,
    pub window: CampPafWindow,
    /// SetBeforeStatus40D1B0: card +140 HP and +144 ceiling. Enemy cards
    /// (a different class) have none.
    pub before_status: Option<[i32; 2]>,
    /// Object13 as the last Update40D380 left it in grow mode; None keeps
    /// the base Update's live SetNumber2(hp, ceiling, 4, -1).
    pub hp_number: Option<CampUseHpNumber>,
}

/// Update40D380 (GetEffectType+118 == 1): 0x80050F69 when the live ceiling
/// exceeds +144 (which it then raises), else 0x80000000.
pub const HP_RAISED_COLOUR: u32 = 0x8005_0F69;
pub const HP_GROW_COLOUR: u32 = 0x8000_0000;

/// Grow-mode object13 (HP "cur/max", 4 digits): SetNumber2(+140, +144, 4,
/// colour) after the base Update. CCampNumberObject::ReflectSpriteState
/// 322330 keeps the template alpha and takes RGB from `colour`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseHpNumber {
    pub hp: i32,
    pub max: i32,
    pub colour: u32,
}

impl CampUseTargetCard {
    /// SetBeforeStatus40D1B0: +140 = life+0, +144 = clamped ceiling.
    fn set_before_status(&mut self, life: CampUseLife) {
        self.before_status = Some([life.hp, life.ceiling()]);
    }
    /// Update40D3BC..40D4BC. A missing life returns before SetNumber2, so
    /// the previous colour stays (it persists until the next Update).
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

/// CCampChrAbilityWindow::DispStatusHiLow 40C650: an unchanged row keeps the
/// template (SetNumber colour -1), a rise draws 0x80050F69, a fall 0x80500A00.
pub const STAT_LOWERED_COLOUR: u32 = 0x8050_0A00;

/// One of objects 6..9 (3 digits) as SetNumber left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseStatNumber {
    pub value: i32,
    pub colour: u32,
}

/// The four rows: GetStrAttack 31AB00 and GetDefense 31A9F0 (status
/// halfwords +14/+16 and +18/+1A plus GetItemParam 31A320's first equipped
/// weapon/armour value), then Update40C7FC..40C864's +1C/+1E and +20/+22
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

/// CCampChrAbilityWindow (PartyStatus+150): grow mode's strength, defense,
/// evasion and luck rows for the selected card's character. Init40C9F0 runs
/// SetBeforeStatus, Setup 0x1C2, entry 0x1C4 and Update; a card move or the
/// PartyStatus DeleteThis deletes it (DeleteThis40C610: exit 0x1C6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampUseAbility {
    pub character: u32,
    /// The card whose PartyStatus object (slot + 5) placed the window.
    pub slot: u8,
    /// SetBeforeStatus40C390: +144, +14C, +150, +154. Only Init writes it,
    /// so repeated uses keep comparing against the opening stats.
    pub before: Option<[i32; 4]>,
    /// Objects 2..9 as the last Update40C720 left them; it returns before
    /// any SetCampMsg/SetNumber without a life.
    pub numbers: Option<[CampUseStatNumber; 4]>,
    /// PlayUseEffect40C520: PartyStatus+158 bits 0x40/0x80/0x100/0x200 play
    /// GetEffectID 0x1C8 at objects 10..13. DeleteThis' DeleteEffect clears it.
    pub effects: u16,
    pub window: CampPafWindow,
}

impl CampUseAbility {
    /// Update40C720..40C9C4 through DispStatusHiLow40C650.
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
    /// The primitives (objects 10..13) whose SetEffect PlayUseEffect enabled.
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

/// Native battle target rows are retained independently of persistent cards.
/// Enemy uses numberFFFFFFFF; its actual number supplies the dynamic label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BattleCampTarget {
    pub actor: Option<ActorId>,
    pub character: u32,
    pub instance: u16,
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
    pub applied: Option<CampUseApplied>,
    pub effect_timer_bits: u32,
    /// The clock of PlayUseEffect's CCampPlayPafAnim children (SetEffect
    /// 40D520). They play their own PAF (456/458, 37/43 frames) from creation,
    /// independent of +148's 16-frame expiry, until IsEffectPlaying40CED0
    /// deletes them at its end or the use's windows go.
    pub fx_clock_bits: u32,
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
    /// Grow mode's CCampChrAbilityWindow for the selected card, and deleted
    /// ones still playing their exit with their last numbers.
    pub ability: Option<CampUseAbility>,
    pub ability_exits: Vec<CampUseAbility>,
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
        let geometry = CampUseGeometry::load_context(layout, true, false, false, false)?;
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
                before_status: None,
                hp_number: None,
            });
            if !target.enemy {
                // Init40D4E0: SetBeforeStatus, then the base Init's Update.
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
            phase: if direct_ask {
                CampUsePhase::Asking
            } else {
                CampUsePhase::Selecting
            },
            ask,
            applied: None,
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
        // Init40BB60: kind6 builds one card for the current character at
        // object1 (anchor slot0), valid per IsCharaValid's tactic flag.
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
                .ok_or_else(|| unsupported("Camp Use card Setup lifecycle is absent"))?;
            // Init40B824: the card's +114 byte is IsCharaValid40B130.
            let eligible = valid[slot];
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
                before_status: None,
                hp_number: None,
            });
            // Init40D4E0: SetBeforeStatus, then the base Init's Update.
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
            applied: None,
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
    pub fn effect_timer(&self) -> f32 {
        f32::from_bits(self.effect_timer_bits)
    }
    pub fn fx_clock(&self) -> f32 {
        f32::from_bits(self.fx_clock_bits)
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
            && self
                .ability
                .as_ref()
                .is_none_or(|ability| ability.window.idle())
            && self
                .ability_exits
                .iter()
                .all(|ability| ability.window.idle())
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
    /// Init40BA40 (PartyStatus+118 == 1 outside kind6): the window exists only
    /// in grow mode. Battle Use never builds it.
    pub fn ability_owned(&self) -> bool {
        !self.selection.battle && self.selection.grow() && self.selection.book_tactic().is_none()
    }
    /// Init40BA40 / OnCursorMoveStart40A6FC..40A824: delete the previous
    /// window (DeleteThis40C610 plays exit 0x1C6 after DeleteEffect), then
    /// build one for the selected card. `stats` is the character's rows now,
    /// None without a life (SetBeforeStatus and Update both return early).
    fn open_ability(&mut self, stats: Option<[i32; 4]>, sync: f32) -> io::Result<()> {
        self.delete_ability(sync);
        let slot = self.selected;
        let character = self.cards[usize::from(slot)].character;
        if self.geometry.anchor(usize::from(slot) + 4, false).is_none() {
            return Err(unsupported("Camp Use ability window anchor is absent"));
        }
        let mut window = CampPafWindow::with_setup(450, self.geometry.member(450), sync)
            .ok_or_else(|| unsupported("Camp Use ability window Setup lifecycle is absent"))?;
        if !window.play(452, self.geometry.member(452), true, sync) {
            return Err(unsupported(
                "Camp Use ability window entry lifecycle is absent",
            ));
        }
        let mut ability = CampUseAbility {
            character,
            slot,
            before: stats,
            numbers: None,
            effects: 0,
            window,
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
    /// PartyStatus object (slot + 5): member 250 primitive slot + 4.
    pub fn ability_anchor(&self, slot: u8, wide: bool) -> Option<[i16; 2]> {
        self.geometry.anchor(usize::from(slot) + 4, wide)
    }
    /// SetEffect40D520 plays at the object's sprite, as `fx_anchor_at` does.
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
        // PartyStatus DeleteThis409870 deletes the ability window first.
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
    /// GetEffectID40CF90: GetEffectType(+118)==1 plays PAF0x1C8, else 0x1CA.
    pub fn fx_member(&self) -> u16 {
        if self.selection.grow() { 456 } else { 458 }
    }
    pub fn fx_pose(&self) -> Option<Paf> {
        // Kind6 PlayUseEffect creates OrderGet instead of the recovery FX.
        if !matches!(
            self.phase,
            CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible
        ) || self.selection.book_tactic().is_some()
        {
            return None;
        }
        // The effect window plays its whole flipbook on its own clock, not
        // just the 16 frames +148 runs before Work's expiry Update.
        Some(
            self.geometry
                .member_opt(self.fx_member())?
                .evaluate(self.fx_clock(), [0, 0])
                .snapshot(),
        )
    }
    /// PlayUseEffect40D024..40D07C: SetEffect(object22) for +158 bits 0x10
    /// and 0x20, SetEffect(object6) for byte1 0x04. Returns primitive slots.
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
    /// Work409D28: all-target rows run PlayUseEffect on every card, other
    /// rows only on the selected one; all read the shared +158 word.
    fn set_feedback(&mut self, feedback: u16) {
        let selected = usize::from(self.selected);
        for (slot, card) in self.cards.iter_mut().enumerate() {
            if self.all || slot == selected {
                card.feedback = feedback;
            }
        }
        // Work409DA4: then the ability window's PlayUseEffect40C520.
        if let Some(ability) = self.ability.as_mut() {
            ability.effects = feedback & 0x3c0;
        }
    }
    /// Work409C44..409CDC, before ItemConsumeEffect: SetBeforeStatus on
    /// every card when +110 (all) is set, else on the selected card; kind6
    /// calls SetGetTacticsBook there instead.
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
    /// Cards whose Update40D380 Work calls: every card when +110 is set,
    /// else the selected one (409EF0/409F6C skip, 40A028/40A058 timer).
    fn updated_slots(&self) -> Vec<usize> {
        (0..self.cards.len())
            .filter(|&slot| self.all || slot == usize::from(self.selected))
            .collect()
    }
    /// ItemConsumeEffect409AB8/409B30: mode4/5 visit every provider id,
    /// other rows the selected card's character.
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
                    // Work409EAC: with +144 stopped, the skip Updates the
                    // cards (World::run_camp_use_input) and starts +144; +148
                    // keeps running. It never calls ItemConsumeEffect again.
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
    /// Work409FC8..40A0A4: +148 runs from PlayUseEffect until it passes 16,
    /// also after a skip (409EAC only starts +144). Expiry Updates the cards
    /// (the return value), stops +148 (7F7FFFFF) and restarts +144 at 0.
    fn advance_effect(&mut self, sync: f32) -> bool {
        let mut update = false;
        if matches!(
            self.phase,
            CampUsePhase::EffectVisible | CampUsePhase::ReturnVisible
        ) {
            // CCampPlayPafAnim::Run 3198B0 keeps running its window's PAF;
            // past the end it holds the last (hidden) key.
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
                .applied
                .as_ref()
                .map_or(0, CampUseApplied::retained_bytes)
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
        let people = &self.session_seed.as_ref().unwrap().state.people;
        let valid = if let Some(id) = selection.book_tactic() {
            // IsCharaValid40B130: a tactic below0x32 that is not yet learned.
            vec![id < 0x32 && !flags.get(0x3b6 + u32::from(id))]
        } else {
            // IsCharaValid40B210..40B3F0 field rows: mode1/2 ask IsItemUsed
            // for the card; mode4 accepts every card when any provider id
            // passes; other modes are valid. Current = config+830 owner.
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
        let first_stack = self.stage_camp_use_first_stack(child)?;
        let applied = CampUseApplied {
            token: child.token,
            patches,
            people: Vec::new(),
            manager: None,
            first_stack,
        };
        // All personal, inventory and cleanup validation is complete. Publish
        // only HP, preserving status+54 and every unrelated prefix/manager byte.
        let people = &mut self.session_seed.as_mut().unwrap().state.people;
        child.set_before_status(people);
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
        // The card facts stay until Work's Update (update_camp_use_cards).
        child.effect_timer_bits = 0;
        child.fx_clock_bits = 0;
        child.return_timer_bits = 0;
        self.play_camp_sound(use_sound(&child.selection));
        Ok(())
    }
    /// SetBeforeStatus40C390 / Update40C720 rows for `character`; None when
    /// the character has no life record (both return before writing).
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
    /// Update40D380 on the cards Work selects: the base Update40D810 redraws
    /// the live facts (it returns early without a life), then grow mode
    /// overrides object13. Enemy cards are a different class.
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
    /// The first native matching stack must accept SetPossessionItem(-1)
    /// before any field writer publishes (the later count1 removal).
    fn stage_camp_use_first_stack(
        &self,
        child: &CampItemUse,
    ) -> io::Result<Option<CampUseInventoryRow>> {
        if !child.selection.consumes() {
            return Ok(None);
        }
        let seed = self.session_seed.as_ref().unwrap();
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let inventory = &seed
            .state
            .people
            .get(child.selection.inventory_owner)
            .ok_or_else(|| unsupported("Camp Use inventory owner disappeared"))?
            .inventory;
        let item = u32::from(child.selection.row.raw.item());
        let (index, _) = inventory
            .search(item, 0)
            .ok_or_else(|| unsupported("Camp Use first native matching stack is absent"))?;
        let row = CampUseInventoryRow::capture(inventory, index as u8).unwrap();
        if inventory.clone().set_possession_item(&table, item, -1)? != 0 {
            return Err(unsupported("Camp Use native count1 removal cannot commit"));
        }
        Ok(Some(row))
    }
    /// Work409CE4 ItemConsumeEffect for every field writer except 0x16:
    /// staged state, manager and Random publish together, then the changed
    /// prefixes and manager stay leased until count1 consumption.
    fn apply_camp_use_field_effect(
        &mut self,
        child: &mut CampItemUse,
        flags: &EventFlags,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if child.applied.is_some() {
            return Ok(());
        }
        if !self.camp_use_selection_live(child.selection, flags) {
            return Err(unsupported(
                "Camp Use source/context changed before its field effect",
            ));
        }
        self.require_field_effect_context()?;
        if self.game_mode.menu.items_use_provider != Some(child.provider) {
            return Err(unsupported("Camp Use retained provider owner changed"));
        }
        let manager_before = self
            .special_effects
            .clone()
            .filter(|manager| manager.equipment_owned)
            .ok_or_else(|| unsupported("Camp Use field manager disappeared"))?;
        let first_stack = self.stage_camp_use_first_stack(child)?;
        let seed = self.session_seed.as_ref().unwrap();
        let mut state = seed.state.clone();
        let mut manager = manager_before.clone();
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
        let people: Vec<_> = (0..crate::personal::PERSONAL_COUNT as u32)
            .filter_map(|character| {
                let before = seed.state.people.get(character)?.prefix();
                let after = state.people.get(character)?.prefix();
                (before != after).then_some(CampUsePersonPatch {
                    character,
                    before: *before,
                    after: *after,
                })
            })
            .collect();
        let mut residue = state;
        for patch in &people {
            residue
                .people
                .get_mut(patch.character)
                .unwrap()
                .prefix_mut()
                .copy_from_slice(&patch.before);
        }
        if residue != seed.state {
            return Err(unsupported(
                "Camp Use field effect wrote a persistent domain outside its personal lease",
            ));
        }
        let manager = (manager != manager_before).then(|| Box::new([manager_before, manager]));
        // Validation is complete: publish prefixes, manager and Random.
        let live = &mut self.session_seed.as_mut().unwrap().state.people;
        child.set_before_status(live);
        for patch in &people {
            live.get_mut(patch.character)
                .unwrap()
                .prefix_mut()
                .copy_from_slice(&patch.after);
        }
        if let Some(pair) = &manager {
            self.special_effects = Some(pair[1].clone());
        }
        *random = staged_random;
        for card in &mut child.cards {
            if let Some(patch) = people.iter().find(|p| p.character == card.character) {
                card.before_life = Some(CampUseLife::from_prefix(&patch.before));
                card.after_life = Some(CampUseLife::from_prefix(&patch.after));
            }
        }
        child.set_feedback(feedback);
        child.applied = Some(CampUseApplied {
            token: child.token,
            patches: Vec::new(),
            people,
            manager,
            first_stack,
        });
        child.phase = CampUsePhase::EffectVisible;
        // The card facts stay until Work's Update (update_camp_use_cards).
        child.effect_timer_bits = 0;
        child.fx_clock_bits = 0;
        child.return_timer_bits = 0;
        self.play_camp_sound(use_sound(&child.selection));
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
            people: Vec::new(),
            manager: None,
            first_stack,
        });
        child.phase = CampUsePhase::EffectVisible;
        child.effect_timer_bits = 0;
        child.fx_clock_bits = 0;
        child.return_timer_bits = 0;
        // Books are mode1: Work409DC0 plays the grow sound for them too.
        self.play_camp_sound(use_sound(&child.selection));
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
            &mut self.special_effects,
        )?;
        child.phase = CampUsePhase::RolledBack;
        child.result = 1;
        child.ask = None;
        let grow = child.selection.grow();
        for card in &mut child.cards {
            card.feedback = 0;
            card.after_life = None;
            card.presentation = self.camp_use_card_presentation(card.character);
            // Port-only undo: object13 returns to its Init state as well.
            let life = self
                .session_seed
                .as_ref()
                .and_then(|seed| seed.state.people.get(card.character))
                .map(|person| CampUseLife::from_prefix(person.prefix()));
            if let (Some(life), Some(_)) = (life, card.before_status) {
                card.set_before_status(life);
                card.update_hp_number(Some(life), grow);
            }
        }
        // Port-only undo: the ability windows return to their Init state too.
        for ability in child.ability.iter_mut().chain(&mut child.ability_exits) {
            let stats = self.camp_use_ability_stats(ability.character)?;
            ability.before = stats;
            ability.effects = 0;
            ability.update(stats);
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
        applied.validate(
            &self
                .session_seed
                .as_ref()
                .ok_or_else(|| unsupported("Camp Use persistent HP owner disappeared"))?
                .state
                .people,
            self.special_effects.as_ref(),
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
        let Some(mut child) = self.game_mode.menu.items_use.take() else {
            return;
        };
        let before = child.phase;
        let sound = child.input(pad.held, pad.pressed, directions, sync);
        // LastAsk OnPush 0x408438: Yes calls SetNoExitShortCat(true).
        if before == CampUsePhase::Asking
            && child.phase == CampUsePhase::AskResult
            && child.ask.as_ref().is_some_and(|ask| ask.result == 2)
        {
            self.game_mode.menu.no_exit_shortcut = true;
        }
        // Work409EAC..409F80: the skip Updates the cards in the same Work
        // (not the ability window, which only the +148 expiry updates).
        if before == CampUsePhase::EffectVisible && child.phase == CampUsePhase::ReturnVisible {
            self.update_camp_use_cards(&mut child);
        }
        // OnCursorMoveStart40A6FC: a card move rebuilds the ability window.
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
        self.game_mode.menu.items_use = Some(child);
        if let Some(sound) = sound {
            self.play_camp_sound(sound);
        }
    }
    /// At most one old child result crosses a Work boundary in one Run.
    /// `random` is the native Random(unsigned) table (SE0x34's draw).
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
                            // Battle Work DeleteThis(false) bypasses recovery
                            // display timers. Consumption stays with Action.
                            child.phase = CampUsePhase::TargetDone;
                            child.result = 2;
                            child.exit_cards(sync);
                        } else if child.selection.book_tactic().is_some() {
                            self.apply_camp_use_book(&mut child, flags, sync)?;
                        } else if child.selection.effect() & 0xfff == 0x16 {
                            self.apply_camp_use_recovery(&mut child, flags)?;
                        } else {
                            self.apply_camp_use_field_effect(&mut child, flags, random)?;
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
                    if child.advance_effect(sync) {
                        self.update_camp_use_cards(&mut child);
                        // Work40A078: +150's Update follows the cards'.
                        if let Some(character) = child.ability.as_ref().map(|a| a.character) {
                            let stats = self.camp_use_ability_stats(character)?;
                            child.ability.as_mut().unwrap().update(stats);
                        }
                    }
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
                        self.game_mode.menu.no_exit_shortcut = false;
                        child.phase = CampUsePhase::Consumed;
                        return Ok(true);
                    }
                    let consumed = self.consume_camp_use(&mut child, flags)?;
                    if consumed {
                        self.game_mode.menu.items_action = None;
                        self.game_mode.menu.no_exit_shortcut = false;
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

/// USA `CRadiCampBasic::BtlItemUse` 40ED80..40EE98, the mode it hands the
/// hero's `DoUseItem` (vtable+0x1CC a2). ITEM_PARAMETER byte +0x15 bits 3..5
/// equal to 4 or 5 is the party form: 2 for target -1, else 1 (40ED98..40EDB4).
/// Otherwise 3, a character pointer, except that a chosen target (not -1)
/// with effect low bits 0x7C sends its packed number and instance as 4
/// (40EE90..40EECC); the target -1 arm 40EDC0..40EE08 jumps past that test.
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
