//! USA equipment-effect ownership used by the field camp.
//! Execute2E02F0, Abort2E4970, ParamUp2E92A0/2E9580, and
//! SetItemEquipmentSpecialEffect2DFA70. Battle activation is a separate owner.
use super::special_effects::{CharacterEffects, SpecialEffectCollection, SpecialEffectElement};
use crate::{game_state::PersistentGameState, personal::PersonalData};
use std::io;

fn i16_at(p: &PersonalData, offset: usize) -> i32 {
    i16::from_le_bytes(p.prefix()[offset..offset + 2].try_into().unwrap()) as i32
}
fn i32_at(p: &PersonalData, offset: usize) -> i32 {
    i32::from_le_bytes(p.prefix()[offset..offset + 4].try_into().unwrap())
}
fn add16(p: &mut PersonalData, offset: usize, amount: i32) {
    let value = (i16_at(p, offset).wrapping_add(amount) as i16).to_le_bytes();
    p.prefix_mut()[offset..offset + 2].copy_from_slice(&value);
}
fn add_hp(p: &mut PersonalData, amount: i32) {
    let value = i32_at(p, 8).wrapping_add(amount);
    p.prefix_mut()[8..12].copy_from_slice(&value.to_le_bytes());
    if amount < 0 {
        let limit = i32_at(p, 4).wrapping_add(value).max(0).min(i32_at(p, 12));
        let hp = i32_at(p, 0).max(0).min(limit);
        p.prefix_mut()[0..4].copy_from_slice(&hp.to_le_bytes());
    }
}
fn hp_ceiling(p: &PersonalData) -> i32 {
    let sum = i32_at(p, 4).wrapping_add(i32_at(p, 8));
    if sum < 0 { 0 } else { sum.min(i32_at(p, 12)) }
}
/// USA2E0EE0..2E0F74: signed add, the ceiling first, then the zero floor.
fn recover_hp(p: &mut PersonalData, gain: i32) {
    let limit = hp_ceiling(p);
    let hp = i32_at(p, 0).wrapping_add(gain);
    let hp = if limit < hp { limit } else { hp.max(0) };
    p.prefix_mut()[0..4].copy_from_slice(&hp.to_le_bytes());
}
/// USA2E1860..2E19B8: signed halfword add, >=1000 stores 999, <0 stores 0.
fn raise_stat(p: &mut PersonalData, offset: usize, amount: i32) {
    let stat = i16_at(p, offset).wrapping_add(amount);
    let stat = if stat >= 1000 { 999 } else { stat.max(0) };
    p.prefix_mut()[offset..offset + 2].copy_from_slice(&(stat as i16).to_le_bytes());
}

/// USA2E8DE0/2E8FC0 shared Init/Run transition. Runtime is the full stored
/// amount and the active byte; unsigned DIVU matters for negative clock words.
fn update_time_window(
    effect: &mut SpecialEffectElement,
    person: Option<&mut PersonalData>,
    clock: i32,
) {
    if effect.runtime[0] == 0 {
        return;
    }
    let day = (0x13c680..0x3b5380).contains(&((clock as u32) % 0x4f1a00));
    let active = match effect.id & 0xfff {
        0x23 => day,
        0x24 => !day,
        _ => return,
    };
    if active == (effect.runtime[1] != 0) {
        return;
    }
    effect.runtime[1] = u32::from(active);
    if let Some(person) = person {
        let amount = effect.runtime[0] as i32;
        let amount = if active {
            amount
        } else {
            amount.wrapping_neg()
        };
        for offset in [0x16, 0x1a, 0x1e, 0x22] {
            add16(person, offset, amount);
        }
    }
}

/// USA2E9190: Finish observes the latch, not the current clock window.
fn finish_time_window(effect: &SpecialEffectElement, person: Option<&mut PersonalData>) {
    if effect.runtime[1] != 0
        && let Some(person) = person
    {
        let amount = (effect.runtime[0] as i32).wrapping_neg();
        for offset in [0x16, 0x1a, 0x1e, 0x22] {
            add16(person, offset, amount);
        }
    }
}

/// USA2E62B8..2E6418. Runtime floats are previous hero distance and the
/// accumulated difference. One HP per threshold, discarded excess, no loop.
fn update_walking_hp(
    effect: &mut SpecialEffectElement,
    person: Option<&mut PersonalData>,
    distance: f32,
) {
    let mut previous = f32::from_bits(effect.runtime[0]);
    let mut accumulated = f32::from_bits(effect.runtime[1]);
    let due = crate::combat::effects::walking_hp_progress(
        &mut previous,
        &mut accumulated,
        f32::from_bits(effect.value),
        distance,
    );
    effect.runtime = [previous.to_bits(), accumulated.to_bits()];
    if !due {
        return;
    }
    if let Some(person) = person {
        let sum = i32_at(person, 4).wrapping_add(i32_at(person, 8));
        let limit = if sum < 0 {
            0
        } else {
            sum.min(i32_at(person, 12))
        };
        let next = i32_at(person, 0).wrapping_add(1);
        let hp = if next > limit { limit } else { next.max(0) };
        person.prefix_mut()[0..4].copy_from_slice(&hp.to_le_bytes());
    }
    effect.runtime[1] = 0;
}

/// The field ExecuteSpecialEffect_Main owns this form: it is never admitted
/// with config 220 clear, is an immediate row, or creates an owned class.
pub(super) fn supported(id: u32) -> bool {
    !super::special_effects::execute_admitted(id, false) || field_immediate(id) || owned_class(id)
}

/// Field rows that write at once and create no element (2E06D0, 2E07D0,
/// 2E0D78, 2E0F78, 2E16A0, 2E27B0, 2E2A58).
fn field_immediate(id: u32) -> bool {
    matches!(id & 0xfff, 0x0a..=0x13 | 0x16 | 0x17 | 0x2c..=0x34 | 0x56 | 0x5c)
}

/// All branches admitted here have been followed through their USA vtables.
/// Pure battle effects still have live field records; no battle application is
/// claimed by retaining them. Unowned field Run/Init classes remain refused.
fn owned_class(id: u32) -> bool {
    if super::status_effects::is_status(id) {
        return true;
    }
    let low = id & 0xfff;
    match id >> 12 {
        5 => matches!(low, 1..=9 | 0x14),
        // ChangeKickSE 79, StealUp 7D and AvoidSymbol 7E (vtables 156590,
        // 156570, 156550) inherit the empty Run 2E4CE0.
        2 => {
            matches!(low, 0x19..=0x1d | 0x1f..=0x20 | 0x23..=0x24 | 0x26..=0x29 | 0x36..=0x37 | 0x39 |
            0x3b..=0x3c | 0x3e..=0x45 | 0x49..=0x4e | 0x58 | 0x6c | 0x71..=0x79 | 0x7d..=0x7e |
            0x80 | 0x82)
        }
        // AutoCureHP2 (vtable 1568F0): Run 2E86F0 ends it with 220 clear.
        9 => low == 0x38,
        12 => matches!(low, 0x18..=0x1d | 0x1f..=0x20 | 0x23..=0x24 | 0x26..=0x29 |
            0x36..=0x37 | 0x3e..=0x3f | 0x49..=0x4e | 0x58 | 0x62..=0x70 | 0x81),
        // Script markers (D5): 5D/60/61/80 are plain CSEElementBase (Init
        // 2E4780 returns 0, Run 2E4700 and Finish 2E4770 are empty); 4C, 4E
        // and 5E only store the value at Init and touch GetBtlChr, which is
        // null in the field (2E7690/2E7700, 2E7430/2E74A0, 2E7070/2E70D0).
        14 => matches!(low, 0x4c | 0x4e | 0x5d | 0x5e | 0x60 | 0x61 | 0x80),
        _ => false,
    }
}

/// Native globals the field ExecuteSpecialEffect_Main reaches outside the
/// manager and its life data. Category C skill rows reach neither.
#[derive(Default)]
pub(super) struct FieldEffectHost<'a> {
    /// The shared Random 1239F0, drawn only by grow row 0x34 (2E1808/2E1820).
    pub(super) random: Option<&'a mut crate::rng::EngineRandom>,
    /// The 2082 person-form owner of values 1 and 2 (2E4020/2E4200).
    pub(super) forms: Option<super::person_form::PersonForms<'a>>,
}

impl<'a> FieldEffectHost<'a> {
    pub(super) fn new(
        random: Option<&'a mut crate::rng::EngineRandom>,
        forms: Option<super::person_form::PersonForms<'a>>,
    ) -> Self {
        Self { random, forms }
    }

    /// Person 45's +77 model as the last 2082 form wrote it.
    pub(super) fn written_form(&self) -> Option<u8> {
        self.forms.as_ref().and_then(|forms| forms.written)
    }
}

impl SpecialEffectCollection {
    /// USA2E4970 with maskFFFF and signed-1 parameter: first match, or
    /// all live records for ID0. Caller stages state/manager for atomic errors.
    pub(super) fn abort_field_id(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        id: u32,
    ) -> io::Result<()> {
        self.abort_field_owner_id(state, (character, 0), id)
    }

    /// Abort2E4970 for one number/instance owner; numbers >=305 also compare
    /// the instance (2E44E0..2E4508) and have no field life data to restore.
    pub(super) fn abort_field_owner_id(
        &mut self,
        state: &mut PersistentGameState,
        owner: (u32, u32),
        id: u32,
    ) -> io::Result<()> {
        let records: Vec<_> = self
            .for_character(owner.0, owner.1)
            .into_iter()
            .flat_map(|o| o.elements.iter())
            .filter(|e| e.id != 0 && (id == 0 || e.id & 0xffff == id))
            .take(if id == 0 { usize::MAX } else { 1 })
            .map(|e| (e.id, e.value))
            .collect();
        // Refuse an unknown Finish before applying any earlier record.
        for &(effect, _) in &records {
            if !self.equipment_owned || !owned_class(effect) {
                return Err(io::Error::other(format!(
                    "P24 unowned field Finish {effect:#06x}"
                )));
            }
        }
        for (effect, value) in records {
            self.abort_owner_effect(state, owner, effect, value)?;
        }
        Ok(())
    }

    /// USA2E43E8..4474: equipment categories2..7 stack; other categories
    /// remove one 0/1/9/B record in that exact order before Init.
    pub(super) fn replace_field_categories(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        id: u32,
    ) -> io::Result<()> {
        self.replace_owner_categories(state, (character, 0), id)
    }

    pub(super) fn replace_owner_categories(
        &mut self,
        state: &mut PersistentGameState,
        owner: (u32, u32),
        id: u32,
    ) -> io::Result<()> {
        if !(2..8).contains(&(id >> 12)) {
            for category in [0, 0x1000, 0x9000, 0xb000] {
                self.abort_field_owner_id(state, owner, category | (id & 0xfff))?;
            }
        }
        Ok(())
    }

    pub(super) fn install_character_equipment(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        table: &lycoris_formats::item_parameters::ItemParameters<'_>,
        host: &mut FieldEffectHost<'_>,
    ) -> io::Result<()> {
        let Some(person) = state.people.get(character) else {
            return Ok(());
        };
        let effects = person
            .inventory
            .entries()
            .filter(|e| e.equipped())
            .map(|e| {
                let p = table.record(u32::from(e.item()))?;
                Ok((u32::from(p.special_effect()), p.effect_parameter()))
            })
            .collect::<io::Result<Vec<_>>>()?;
        let status = person.prefix()[0x54];
        // USA2DFB88..2DFBE8: each equipped item's +6 word goes through the
        // whole ExecuteSpecialEffect_Main, so 372F60 and the type rows may
        // return -1 before any element exists.
        for (id, value) in effects {
            self.execute_equipment_effect(state, character, id, value, host)?;
        }
        if status != 0 {
            // USA2DFC18..2DFC4C: any saved byte is cleared and dispatched as
            // 0x9000|byte with -1.0, e.g. 10 reaches the 0A cure row.
            state.people.get_mut(character).unwrap().prefix_mut()[0x54] = 0;
            self.execute_equipment_effect(
                state,
                character,
                0x9000 | u32::from(status),
                (-1f32).to_bits(),
                host,
            )?;
        }
        self.install_character_skill(state, character)
    }

    pub(super) fn install_character_skill(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
    ) -> io::Result<()> {
        let Some(person) = state.people.get(character) else {
            return Ok(());
        };
        let skill = person.prefix()[0x58];
        let rank = person.prefix()[0x59];
        self.execute_character_skill(state, character, skill, rank)
    }

    /// DisplaySkillSpEffect also applies a candidate without changing the
    /// equipped skill/progress bytes (USA319B70, GetSkillStatusDiff319C80).
    pub(super) fn execute_character_skill(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        skill: u8,
        rank: u8,
    ) -> io::Result<()> {
        if skill != 0 && rank != 0 {
            let row = self
                .skill_parameters
                .get(usize::from(skill - 1))
                .ok_or_else(|| io::Error::other("P24 skill effect source row absent"))?;
            let value = skill_rank_value(&self.skill_parameters, skill, rank)
                .ok_or_else(|| io::Error::other("P24 skill rank outside native table"))?;
            let id = (row[0] & 0xfff) | 0xc000;
            // Category C is never admitted to grow 0x34 or the 2082 forms.
            self.execute_equipment_effect(
                state,
                character,
                id,
                value,
                &mut FieldEffectHost::default(),
            )?;
        }
        Ok(())
    }

    pub(super) fn disarm_character_skill(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
    ) -> io::Result<()> {
        // DisarmSkillSpEffect319B20 and SwapSkillData3FA330 use the
        // manager's first masked match, not a character-wide group abort.
        let old = self
            .for_character(character, 0)
            .into_iter()
            .flat_map(|owner| owner.elements.iter())
            .find(|e| e.id & 0xff000 == 0xc000)
            .map(|e| e.id);
        if let Some(id) = old {
            self.abort_field_id(state, character, id)?;
        }
        Ok(())
    }

    pub(super) fn execute_equipment_effect(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        id: u32,
        value: u32,
        host: &mut FieldEffectHost<'_>,
    ) -> io::Result<()> {
        self.execute_field_effect(state, (character, 0), id, value, host)
    }

    /// USA ExecuteSpecialEffect_Main 2E02F0 on the field manager: admission,
    /// the immediate rows, then tail 2E43E8 and the class Init. `owner` is
    /// the target number and instance; GetLifeData 2E5440 finds no field
    /// record for numbers >=305, so their Init writes no life data. Only the
    /// Random-drawing 0x34 row and the 2082 forms read `host`.
    pub(super) fn execute_field_effect(
        &mut self,
        state: &mut PersistentGameState,
        owner: (u32, u32),
        id: u32,
        value: u32,
        host: &mut FieldEffectHost<'_>,
    ) -> io::Result<()> {
        if !super::special_effects::execute_admitted(id, state.flags.get(220)) {
            return Ok(());
        }
        let low = id & 0xfff;
        // 2E3FA0..2E3FC0: only value0 news ForConeria; 1/2 transform person
        // 45 below; any other value reaches the tail empty.
        if low == 0x82 && value != 0 && !matches!(value, 1 | 2) {
            return Ok(());
        }
        if !self.equipment_owned || !supported(id) || state.flags.get(220) {
            return Err(io::Error::other(format!(
                "P24 unowned equipment effect {id:#06x} (field owner required)"
            )));
        }
        if low == 0x82 && value != 0 {
            // 2E4020 (1) / 2E4200 (2) rewrite literal person45 and re-enter
            // this manager through SetEquipedItemByIndex, then reach tail
            // 2E43E8 with no element; category 2 aborts nothing there.
            return super::person_form::execute_person_form(state, Some(&mut *self), value, host);
        }
        if super::status_effects::is_status(id) {
            return self.execute_status(state, owner, id, value);
        }
        if field_immediate(id) {
            self.execute_field_immediate(state, owner, id, value, host)?;
            return self.replace_owner_categories(state, owner, id);
        }
        let character = owner.0;
        self.replace_owner_categories(state, owner, id)?;
        let mut element = SpecialEffectElement {
            id,
            value,
            runtime: [0; 2],
        };
        if matches!(id, 0xc062..=0xc06b) {
            element.runtime = [value, if low == 0x6b { 0xff } else { low - 0x61 }];
        }

        if id >> 12 == 12 && matches!(low, 0x18 | 0x3e..=0x3f | 0x49..=0x4e | 0x6d..=0x70) {
            element.runtime[0] = value;
        }
        if matches!(id >> 12, 2 | 12) && matches!(low, 0x26..=0x29) {
            // USA2E8C00: +18 type byte, +1C full amount.
            element.runtime = [[3, 2, 4, 1][(low - 0x26) as usize], value];
        }
        if matches!(id, 0x2037 | 0xc037) {
            // Constructor2E1D24 and Init2E8860; field Run returns before reading.
            element.runtime = [(-1f32).to_bits(), value];
        }

        if id == 0xc081 {
            // USA2E5B00/2E5C50 use the full signed word, not a halfword.
            element.runtime[0] = value;
            if let Some(person) = state.people.get_mut(character) {
                for offset in [0x16, 0x1a, 0x1e, 0x22] {
                    add16(person, offset, value as i32);
                }
                add_hp(person, value as i32);
            }
        }
        if id == 0x2077 {
            // USA2E6520: always set the flag, then wrapping ADDIU count+1.
            state.set_config_event_flag(914, true);
            self.hunter_count = self.hunter_count.wrapping_add(1);
        }
        if id == 0x2079 {
            // USA2E6100: the two-bit field 0x378..0x379 takes 1, then count+1.
            state.set_config_event_flag(0x378, true);
            state.set_config_event_flag(0x379, false);
            self.kick_count = self.kick_count.wrapping_add(1);
        }
        if id == 0x207e {
            // USA2E5E70: flag 0x1CB, then count+1.
            state.set_config_event_flag(0x1cb, true);
            self.avoid_count = self.avoid_count.wrapping_add(1);
        }
        if id == 0x207d {
            // USA2E5F50: +18 keeps the value word for BtlStart 2E5F60.
            element.runtime[0] = value;
        }
        if id == 0x9038 {
            // Case 2E1D48..2E1DAC: +1C = -1.0; Init 2E51A4 stores FLT_MAX.
            element.runtime = [f32::MAX.to_bits(), (-1f32).to_bits()];
        }
        if matches!(id, 0x2023 | 0x2024 | 0xc023 | 0xc024) {
            element.runtime[0] = value;
            let clock = state.config.world_clock().current();
            update_time_window(&mut element, state.people.get_mut(character), clock);
        }
        if id == 0x2039 {
            // USA2E84B0 is LHU, not LH. The setting is additive and only
            // literal character1 changes it, irrespective of current hero.
            let amount = i32::from(value as u16);
            element.runtime[0] = amount as u32;
            if character == 1 && amount != 0 {
                let current = state.config.hero_speed_setting();
                state.set_hero_speed_setting(
                    (if current == 0 { 120i32 } else { current }).wrapping_add(amount),
                );
            }
        }
        if let Some(person) = state.people.get_mut(character) {
            if id >> 12 != 5 {
                let mut amount = value as i16 as i32;
                // ParamUp stores the amount actually applied, not merely its
                // authored percent. Finish subtracts that saved amount.
                if let Some(offset) = match low {
                    0x1b => Some(0x14),
                    0x58 => Some(0x18),
                    0x1d => Some(0x1c),
                    _ => None,
                } {
                    amount = amount.wrapping_mul(i16_at(person, offset)) / 100;
                }
                let offset = match low {
                    0x19..=0x1b => Some(0x16),
                    0x1f | 0x58 => Some(0x1a),
                    0x1c..=0x1d => Some(0x1e),
                    0x20 | 0x71 => Some(0x22),
                    _ => None,
                };
                if let Some(offset) = offset {
                    add16(person, offset, amount);
                    element.runtime[0] = amount as u32;
                }
                if low == 0x6c {
                    add_hp(person, amount);
                    element.runtime[0] = amount as u32;
                }
            }
        } else if matches!(low, 0x19..=0x1d | 0x1f | 0x20 | 0x58 | 0x6c | 0x71) {
            // ParamUp Init 2E92DC..2E92E4 stores (s16)value before its NULL
            // GetLifeData test; no percent base or bonus write follows.
            element.runtime[0] = value as i16 as i32 as u32;
        }
        self.push_owner_element(owner, element);
        Ok(())
    }

    /// 2E44C8..2E458C: the first manager keyed on the number (and instance
    /// for numbers >=305), else a new one at the tail with this instance.
    fn push_owner_element(&mut self, owner: (u32, u32), element: SpecialEffectElement) {
        let (character, variant) = owner;
        let index = self
            .owners
            .iter()
            .position(|o| o.character == character && (character < 305 || o.variant == variant))
            .unwrap_or_else(|| {
                self.owners.push(CharacterEffects {
                    character,
                    variant,
                    elements: Vec::new(),
                });
                self.owners.len() - 1
            });
        self.owners[index].elements.push(element);
    }

    /// The field arms (config 220 clear) of the heal, grow, tactic and
    /// dumpling rows. A nonzero instance, or a number without a field record,
    /// skips the life writes (2E0E48, 2E1080, 2E16D0, 2E2B80).
    fn execute_field_immediate(
        &mut self,
        state: &mut PersistentGameState,
        owner: (u32, u32),
        id: u32,
        value: u32,
        host: &mut FieldEffectHost<'_>,
    ) -> io::Result<()> {
        let (character, variant) = owner;
        let amount = value as i32;
        let low = id & 0xfff;
        if (0x0a..=0x13).contains(&low) {
            // 2E06D0/2E07D0: Abort ailment(s) in 0/9/B/E on the target.
            let ailments = if low == 0x13 { 1..10 } else { low - 9..low - 8 };
            for ailment in ailments {
                for category in [0, 0x9000, 0xb000, 0xe000] {
                    self.abort_field_owner_id(state, owner, category | ailment)?;
                }
            }
            return Ok(());
        }
        if low == 0x56 {
            // 2E27E0..2E2828: the value's low byte below 50 sets 0x3B6+byte.
            if (value & 0xff) < 0x32 {
                state.set_config_event_flag(0x3b6 + (value & 0xff), true);
            }
            return Ok(());
        }
        if low == 0x5c {
            // 2E2A70..2E2AD8: the same parameter re-dispatched as F000|17.
            self.execute_field_effect(state, owner, (id & 0xf000) | 0x17, value, host)?;
        }
        if variant != 0 {
            return Ok(());
        }
        if low == 0x5c {
            // 2E2B8C..2E2C74: a party member's gauge is hero 1's +24 byte.
            let gauge_owner = if state
                .config
                .party()
                .iter()
                .any(|&member| u32::from(member) == character)
            {
                1
            } else {
                character
            };
            if let Some(person) = state.people.get_mut(gauge_owner) {
                let gauge =
                    i32::from(person.prefix()[0x24]).wrapping_add(amount.wrapping_mul(100) / 100);
                person.prefix_mut()[0x24] = gauge.clamp(0, 100) as u8;
            }
            return Ok(());
        }
        let Some(person) = state.people.get_mut(character) else {
            return Ok(());
        };
        match low {
            0x16 => recover_hp(person, amount),
            // 2E1148..2E1170: value times the clamped ceiling, signed /100.
            0x17 => {
                let gain = amount.wrapping_mul(hp_ceiling(person)) / 100;
                recover_hp(person, gain);
            }
            _ => {
                // 2E16A0: grow rows. 0x34 picks a stat below 999 by Random,
                // or Random(5)+0x2C when none is (0x2D writes nothing). Every
                // caller draws the one global Random 1239F0 (2E1808/2E1820),
                // whether a script, an equipped item or a status byte.
                let mut grow = low;
                if grow == 0x34 {
                    let random = host.random.as_deref_mut().ok_or_else(|| {
                        io::Error::other("grow row 0x34 was reached without the shared Random")
                    })?;
                    let open: Vec<u32> = [(0x2c, 0x14), (0x2e, 0x18), (0x2f, 0x1c), (0x30, 0x20)]
                        .into_iter()
                        .filter(|&(_, offset)| i16_at(person, offset) < 999)
                        .map(|(row, _)| row)
                        .collect();
                    grow = if open.is_empty() {
                        0x2c + random.draw_modulo(5)
                    } else {
                        open[random.draw_modulo(open.len() as u32) as usize]
                    };
                }
                match grow {
                    0x2c => raise_stat(person, 0x14, amount),
                    0x2e => raise_stat(person, 0x18, amount),
                    0x2f => raise_stat(person, 0x1c, amount),
                    0x30 => raise_stat(person, 0x20, amount),
                    0x31 => {
                        // 2E19E0..2E1AB4: base+amount capped by +C, then HP
                        // only re-clamped into the new ceiling.
                        let base = i32_at(person, 4).wrapping_add(amount);
                        let cap = i32_at(person, 12);
                        let base = if cap < base { cap } else { base.max(0) };
                        person.prefix_mut()[4..8].copy_from_slice(&base.to_le_bytes());
                        recover_hp(person, 0);
                    }
                    0x33 => {
                        for offset in [0x14, 0x18, 0x1c, 0x20] {
                            raise_stat(person, offset, amount);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// USA2E4A10..2E4A74: exact masked ID and the authored parameter;
    /// one match only, including when identical accessories have two records.
    pub(super) fn abort_equipment_effect(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        id: u32,
        value: u32,
    ) -> io::Result<()> {
        self.abort_owner_effect(state, (character, 0), id, value)
    }

    /// Abort2E4970 finds the record before any Finish runs, so an ID with no
    /// live record (one 372F60 or a type row never created) is a no-op.
    fn abort_owner_effect(
        &mut self,
        state: &mut PersistentGameState,
        target: (u32, u32),
        id: u32,
        value: u32,
    ) -> io::Result<()> {
        let (character, variant) = target;
        if id == 0 {
            return Ok(());
        }
        let Some(owner) = self
            .owners
            .iter_mut()
            .find(|o| o.character == character && (character < 305 || o.variant == variant))
        else {
            return Ok(());
        };

        let Some(effect) = owner
            .elements
            .iter_mut()
            .find(|e| e.id & 0xffff == id && e.value == value)
        else {
            return Ok(());
        };
        // Only 2082 value 0 news an element (2E3FC8), so a 1/2 form has no
        // record for Abort2E4970 to find.
        if !self.equipment_owned || !owned_class(id) || state.flags.get(220) {
            return Err(io::Error::other(format!(
                "P24 unowned equipment effect removal {id:#06x}"
            )));
        }
        if super::status_effects::is_status(id) {
            super::status_effects::finish_status(effect, state, character);
            effect.id = 0;
            return Ok(());
        }
        if id == 0x2077 {
            // USA2E64A0: a positive remaining count leaves independent script
            // flag writes alone. Only signed <=0 clears it and clamps count.
            self.hunter_count = self.hunter_count.wrapping_sub(1);
            if self.hunter_count <= 0 {
                state.set_config_event_flag(914, false);
                self.hunter_count = 0;
            }
        }
        if id == 0x2079 {
            // USA2E6070: only a signed count <=0 writes 0 to 0x378..0x379.
            self.kick_count = self.kick_count.wrapping_sub(1);
            if self.kick_count <= 0 {
                state.set_config_event_flag(0x378, false);
                state.set_config_event_flag(0x379, false);
                self.kick_count = 0;
            }
        }
        if id == 0x207e {
            // USA2E5DF0: only a signed count <=0 clears 0x1CB.
            self.avoid_count = self.avoid_count.wrapping_sub(1);
            if self.avoid_count <= 0 {
                state.set_config_event_flag(0x1cb, false);
                self.avoid_count = 0;
            }
        }
        if matches!(id, 0x2023 | 0x2024 | 0xc023 | 0xc024) {
            finish_time_window(effect, state.people.get_mut(character));
        }
        if id == 0xc081
            && let Some(person) = state.people.get_mut(character)
        {
            let amount = (effect.runtime[0] as i32).wrapping_neg();
            for offset in [0x16, 0x1a, 0x1e, 0x22] {
                add16(person, offset, amount);
            }
            add_hp(person, amount);
        }
        if id == 0x2039 && character == 1 && effect.runtime[0] != 0 {
            // USA2E8638..2E8654 also substitutes 120 during removal; it
            // subtracts the stored amount rather than resetting the setting.
            let current = state.config.hero_speed_setting();
            state.set_hero_speed_setting(
                (if current == 0 { 120i32 } else { current })
                    .wrapping_sub(effect.runtime[0] as i32),
            );
        }
        if id >> 12 != 5
            && let Some(person) = state.people.get_mut(character)
        {
            let amount = (effect.runtime[0] as i32).wrapping_neg();
            match id & 0xfff {
                0x19..=0x1b => add16(person, 0x16, amount),
                0x1f | 0x58 => add16(person, 0x1a, amount),
                0x1c..=0x1d => add16(person, 0x1e, amount),
                0x20 | 0x71 => add16(person, 0x22, amount),
                0x6c => add_hp(person, amount),
                _ => {}
            }
        }
        effect.id = 0; // Native Run reclaims the finished element later.
        Ok(())
    }
}

/// ExecuteSkillSpecialEffect 2DF830 reads the value word at row base +
/// `rank * 4` (2DF8CC..2DF908) with no bound: the flags hold a 3-bit rank, so
/// ranks 6 and 7 read on into the next 24-byte row.
pub(crate) fn skill_rank_value(rows: &[[u32; 6]], skill: u8, rank: u8) -> Option<u32> {
    let word = usize::from(skill.checked_sub(1)?) * 6 + usize::from(rank);
    rows.get(word / 6).map(|row| row[word % 6])
}

impl super::World {
    #[cfg(test)]
    pub(crate) fn run_field_equipment_effects(
        &mut self,
        flags: &crate::flags::EventFlags,
        assets: &mut dyn super::EventAssets,
    ) -> io::Result<()> {
        let mut random = crate::rng::EngineRandom::from_seed(0);
        self.run_field_equipment_effects_with_random(flags, assets, &mut random)
    }

    /// USA level2 task, after Scene's clock update and before SceneAfter's script.
    /// Battle lifetimes and query-only imported managers are not owned here.
    /// ForConeria's Run re-enters Execute, so it shares the global Random.
    pub(crate) fn run_field_equipment_effects_with_random(
        &mut self,
        flags: &crate::flags::EventFlags,
        assets: &mut dyn super::EventAssets,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        if !self
            .special_effects
            .as_ref()
            .is_some_and(|m| m.equipment_owned)
        {
            return Ok(());
        }
        self.require_field_effect_context()?;
        let paused = self
            .script_pause
            .pause_mask(self.native_pause_gate())
            .ok_or_else(|| {
                io::Error::other("P24 effect Run requires qualified native pause admission")
            })?
            != 0;
        if flags.get(220) {
            return Err(io::Error::other(
                "P24 battle effect Run/lifetimes remain unowned",
            ));
        }
        let walking_distance =
            if self.application.task_readiness(2) == 4 && !flags.get(0) && !flags.get(99) {
                let hero = self
                    .session_seed
                    .as_ref()
                    .map_or(self.policy.current_character, |seed| {
                        seed.state.config.current_character()
                    });
                self.actors
                    .find(u32::from(hero), 0)
                    .and_then(|id| self.actors.get(id))
                    .map(|actor| actor.walking_distance)
            } else {
                None
            };
        self.session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("P24 effect Run requires persistent life data"))?
            .state
            .config
            .set_world_clock(self.map.world_clock);
        if !paused && self.special_effects.as_ref().unwrap().run_halt == 0 {
            let clock = self.map.world_clock.current();
            // USA2E4AFC/2E4C7C save the next links before the callback. Add is
            // tail insertion30FD80. Indices remain stable until final cleanup.
            let mut owner =
                (!self.special_effects.as_ref().unwrap().owners.is_empty()).then_some(0);
            while let Some(oi) = owner {
                let count = self.special_effects.as_ref().unwrap().owners.len();
                owner = (oi + 1 < count).then_some(oi + 1);
                let mut element = (!self.special_effects.as_ref().unwrap().owners[oi]
                    .elements
                    .is_empty())
                .then_some(0);
                while let Some(ei) = element {
                    let current = &self.special_effects.as_ref().unwrap().owners[oi];
                    element = (ei + 1 < current.elements.len()).then_some(ei + 1);
                    let character = current.character;
                    let id = current.elements[ei].id;
                    if id == 0x2082 {
                        self.run_person_form_equipment(assets, random)?;
                    } else {
                        if id == 0x2078
                            && walking_distance.is_some()
                            && self
                                .session_seed
                                .as_ref()
                                .unwrap()
                                .state
                                .config
                                .party()
                                .iter()
                                .any(|c| u32::from(*c) == character)
                        {
                            self.require_camp_use_write_access(
                                Some(character),
                                "walking equipment HP writer",
                            )?;
                        }
                        let state = &mut self.session_seed.as_mut().unwrap().state;
                        let effect =
                            &mut self.special_effects.as_mut().unwrap().owners[oi].elements[ei];
                        if matches!(id, 0x2023 | 0x2024 | 0xc023 | 0xc024) {
                            update_time_window(effect, state.people.get_mut(character), clock);
                        }
                        if id == 0x9038 {
                            // AutoCureHP2 Run 2E86F0..2E8720 returns 1 with 220
                            // clear; its base Finish 2E4770 is empty.
                            effect.id = 0;
                        }
                        if id == 0x2078
                            && state
                                .config
                                .party()
                                .iter()
                                .any(|c| u32::from(*c) == character)
                            && let Some(distance) = walking_distance
                        {
                            update_walking_hp(effect, state.people.get_mut(character), distance);
                        }
                    }
                }
            }
        }
        self.cleanup_field_equipment_effects()
    }

    /// One remaining field owner of the same native global manager. Classes
    /// have their own readiness/220 gates; there is no blanket battle exclusion.
    pub(super) fn run_remaining_field_effect_owner(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
        character: u32,
        variant: u32,
    ) -> io::Result<()> {
        use crate::combat::effects::{BonusStat, EffectCommand, EffectDisposition, EffectOutput};
        let Some(manager) = self
            .special_effects
            .as_ref()
            .filter(|manager| manager.equipment_owned)
        else {
            return Ok(());
        };
        let Some(owner) = manager.owners.iter().position(|owner| {
            owner.character == character && (character < 305 || owner.variant == variant)
        }) else {
            return Ok(());
        };
        let retained_variant = manager.owners[owner].variant;
        let mut element = (!manager.owners[owner].elements.is_empty()).then_some(0);
        while let Some(index) = element {
            let current = self
                .special_effects
                .as_ref()
                .and_then(|manager| manager.owners.get(owner))
                .ok_or_else(|| io::Error::other("field SE owner disappeared during Run"))?;
            element = (index + 1 < current.elements.len()).then_some(index + 1);
            let record = *current
                .elements
                .get(index)
                .ok_or_else(|| io::Error::other("field SE element disappeared during Run"))?;
            match record.id {
                0x2023 | 0x2024 | 0xc023 | 0xc024 => {
                    let mut next = record;
                    update_time_window(&mut next, None, self.map.world_clock.current());
                    self.field_effect_runtime_mut(owner, index)?.runtime = next.runtime;
                    if next.runtime[1] != record.runtime[1] {
                        let amount = next.runtime[0] as i32;
                        let amount = if next.runtime[1] != 0 {
                            amount
                        } else {
                            amount.wrapping_neg()
                        };
                        let actor = self.battle_effect_callback_actor(character, retained_variant);
                        // This portable handle represents NULL only inside the
                        // immediate NULL dispatcher, which never dereferences it.
                        let target = actor.unwrap_or(crate::actors::ActorId {
                            index: u16::MAX,
                            generation: 0,
                        });
                        let mut commands = [
                            BonusStat::Attack,
                            BonusStat::Defence,
                            BonusStat::Avoidance,
                            BonusStat::Luck,
                        ]
                        .into_iter()
                        .map(|stat| EffectCommand::BonusDelta {
                            actor: target,
                            stat,
                            amount,
                        })
                        .collect::<Vec<_>>();
                        commands.push(EffectCommand::Recalculate { actor: target });
                        self.battle_apply_timer_output(
                            assets,
                            interpreter,
                            character,
                            actor,
                            EffectOutput {
                                disposition: EffectDisposition::Applied,
                                result_flags: [0; 2],
                                commands,
                            },
                        )?;
                    }
                }
                0x2036 | 0xc036 => {
                    if interpreter.flags.get(220) {
                        self.run_remaining_field_auto_cure(
                            assets,
                            interpreter,
                            owner,
                            index,
                            character,
                            retained_variant,
                        )?;
                    }
                }
                0x2037 | 0xc037 => {
                    let clock = self.battle.elapsed;
                    let mut next = f32::from_bits(record.runtime[0]);
                    if interpreter.flags.get(220) && next < clock {
                        if next < 0.0 {
                            next = clock;
                        } else if let Some(actor) =
                            self.battle_effect_callback_actor(character, retained_variant)
                        {
                            let amount = record.runtime[1] as i32;
                            let command = if amount >= 0 {
                                EffectCommand::CureHp { actor, amount }
                            } else {
                                EffectCommand::SpoilHp {
                                    actor,
                                    amount: amount.wrapping_neg(),
                                }
                            };
                            self.battle_apply_timer_output(
                                assets,
                                interpreter,
                                character,
                                Some(actor),
                                EffectOutput {
                                    disposition: EffectDisposition::Applied,
                                    result_flags: [0; 2],
                                    commands: vec![command],
                                },
                            )?;
                        }
                        self.field_effect_runtime_mut(owner, index)?.runtime[0] =
                            crate::camera_runtime::r5900::add(next, 60.0).to_bits();
                    }
                }
                0x2078 => {
                    if let Some(distance) =
                        self.effect_walking_distance(&interpreter.flags, character)?
                    {
                        let mut previous = f32::from_bits(record.runtime[0]);
                        let mut accumulated = f32::from_bits(record.runtime[1]);
                        let due = crate::combat::effects::walking_hp_progress(
                            &mut previous,
                            &mut accumulated,
                            f32::from_bits(record.value),
                            distance,
                        );
                        self.field_effect_runtime_mut(owner, index)?.runtime =
                            [previous.to_bits(), accumulated.to_bits()];
                        if due {
                            self.effect_walking_hp_write(character)?;
                            self.field_effect_runtime_mut(owner, index)?.runtime[1] = 0;
                        }
                    }
                }
                0x2082 => self.run_global_person_form_equipment(assets, interpreter)?,
                // AutoCureHP2 Run 2E86F0..2E8720 ends it while 220 is clear.
                0x9038 if !interpreter.flags.get(220) => {
                    self.field_effect_runtime_mut(owner, index)?.id = 0;
                }
                // The other admitted field classes inherit no-op Run, or are
                // field-created LifeSpan/QueerState classes whose battle hooks
                // have not run. Finite battle-only classes are never exported.
                _ => {}
            }
        }
        Ok(())
    }

    fn field_effect_runtime_mut(
        &mut self,
        owner: usize,
        element: usize,
    ) -> io::Result<&mut SpecialEffectElement> {
        self.special_effects
            .as_mut()
            .and_then(|manager| manager.owners.get_mut(owner))
            .and_then(|owner| owner.elements.get_mut(element))
            .ok_or_else(|| io::Error::other("field SE callback lost its retained element"))
    }

    /// Field runtime[1] is the native selected-element pointer represented by
    /// list index+1, not an ailment number. Abort tombstones retain that index
    /// until unconditional cleanup translates every surviving pointer.
    fn run_remaining_field_auto_cure(
        &mut self,
        assets: &mut dyn super::EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
        owner: usize,
        index: usize,
        character: u32,
        variant: u32,
    ) -> io::Result<()> {
        use crate::combat::effects::{BonusStat, EffectCommand, EffectDisposition, EffectOutput};
        let current = self
            .special_effects
            .as_ref()
            .and_then(|manager| manager.owners.get(owner))
            .ok_or_else(|| io::Error::other("field AutoCure owner absent"))?;
        let record = *current
            .elements
            .get(index)
            .ok_or_else(|| io::Error::other("field AutoCure element absent"))?;
        let selected = (1..=9)
            .find_map(|kind| {
                current
                    .elements
                    .iter()
                    .position(|element| element.id & 0xfff == kind)
            })
            .map(|selected| {
                u32::try_from(selected + 1)
                    .map_err(|_| io::Error::other("field AutoCure pointer is unrepresentable"))
            })
            .transpose()?
            .unwrap_or(0);
        let end = f32::from_bits(record.runtime[0]);
        let clock = self.battle.elapsed;
        if end > 0.0 {
            if selected == 0 {
                self.field_effect_runtime_mut(owner, index)?.runtime = [(-1f32).to_bits(), 0];
            } else if selected != record.runtime[1] {
                self.field_effect_runtime_mut(owner, index)?.runtime = [
                    crate::camera_runtime::r5900::add(clock, f32::from_bits(record.value))
                        .to_bits(),
                    selected,
                ];
            } else if end <= clock {
                for kind in 1..=9 {
                    for group in [0, 0x9000, 0xb000, 0xe000] {
                        let matching = self
                            .special_effects
                            .as_ref()
                            .and_then(|manager| manager.owners.get(owner))
                            .and_then(|owner| {
                                owner
                                    .elements
                                    .iter()
                                    .position(|element| element.id & 0xffff == (group | kind))
                            });
                        let Some(matching) = matching else {
                            continue;
                        };
                        let effect = *self.field_effect_runtime_mut(owner, matching)?;
                        let actor = self.battle_effect_callback_actor(character, variant);
                        let target = actor.unwrap_or(crate::actors::ActorId {
                            index: u16::MAX,
                            generation: 0,
                        });
                        let mut commands = vec![EffectCommand::SetAilment {
                            actor: target,
                            ailment: 0,
                            during_setup: false,
                        }];
                        if effect.id & 0xfff == 8 && effect.runtime[0] != 0 {
                            for stat in [BonusStat::Avoidance, BonusStat::Luck] {
                                commands.push(EffectCommand::BonusDelta {
                                    actor: target,
                                    stat,
                                    amount: 9990,
                                });
                            }
                            commands.push(EffectCommand::Recalculate { actor: target });
                        }
                        self.battle_apply_timer_output(
                            assets,
                            interpreter,
                            character,
                            actor,
                            EffectOutput {
                                disposition: EffectDisposition::Applied,
                                result_flags: [0; 2],
                                commands,
                            },
                        )?;
                        // All native Finish hooks ran before this tombstone.
                        self.field_effect_runtime_mut(owner, matching)?.id = 0;
                    }
                }
                self.field_effect_runtime_mut(owner, index)?.runtime[0] = (-1f32).to_bits();
            }
        } else if selected != 0 {
            self.field_effect_runtime_mut(owner, index)?.runtime = [
                crate::camera_runtime::r5900::add(clock, f32::from_bits(record.value)).to_bits(),
                selected,
            ];
        }
        Ok(())
    }

    /// CureHpWalk queries task2 and direct field hero/party state, never task4
    /// or flag220 (USA2E6200/2E6274/2E62A0).
    pub(super) fn effect_walking_distance(
        &self,
        flags: &crate::flags::EventFlags,
        character: u32,
    ) -> io::Result<Option<f32>> {
        if self.application.task_readiness(2) != 4 || flags.get(0) || flags.get(99) {
            return Ok(None);
        }
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(None);
        };
        if !seed
            .state
            .config
            .party()
            .iter()
            .any(|party| u32::from(*party) == character)
        {
            return Ok(None);
        }
        let hero = self.resolve_inventory_character(9900)?;
        Ok(self
            .actors
            .find(hero, 0)
            .and_then(|actor| self.actors.get(actor))
            .map(|actor| actor.walking_distance))
    }

    pub(super) fn effect_walking_hp_write(&mut self, character: u32) -> io::Result<()> {
        if !self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.people.get(character).is_some())
        {
            return Ok(());
        }
        if !self
            .special_effects
            .as_ref()
            .is_some_and(|manager| manager.equipment_owned)
        {
            return Err(io::Error::other(
                "walking HP writer requires the owned field manager",
            ));
        }
        self.require_camp_use_write_access(Some(character), "walking equipment HP writer")?;
        let person = self
            .session_seed
            .as_mut()
            .and_then(|seed| seed.state.people.get_mut(character))
            .ok_or_else(|| io::Error::other("walking HP personal data disappeared"))?;
        let sum = i32_at(person, 4).wrapping_add(i32_at(person, 8));
        let limit = if sum < 0 {
            0
        } else {
            sum.min(i32_at(person, 12))
        };
        let next = i32_at(person, 0).wrapping_add(1);
        let hp = if next > limit { limit } else { next.max(0) };
        person.prefix_mut()[..4].copy_from_slice(&hp.to_le_bytes());
        self.battle_mirror_personal_life_lane(character, 0, 4)
    }

    /// Native instance-zero StatusParameter borrows this exact personal lane.
    /// Refresh raw cached/retired objects and HP getter views; no action, q10,
    /// damage credit, cure display or RNG is part of this direct-life writer.
    pub(super) fn battle_mirror_personal_life_lane(
        &mut self,
        character: u32,
        at: usize,
        length: usize,
    ) -> io::Result<()> {
        let Some(person) = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(character))
        else {
            return Ok(());
        };
        let lane = person
            .prefix()
            .get(at..at + length)
            .ok_or_else(|| io::Error::other("direct personal writer lane absent"))?
            .to_vec();
        let owners = self
            .battle
            .plugins
            .keys()
            .chain(self.battle.progression.retired_status.keys())
            .copied()
            .filter(|owner| {
                self.battle_status_parameters(*owner)
                    .is_some_and(|parameter| {
                        parameter.persistent_person.map(u32::from) == Some(character)
                    })
            })
            .collect::<std::collections::BTreeSet<_>>();
        for owner in &owners {
            self.battle_status_parameters_mut(*owner)
                .and_then(|parameter| parameter.life.get_mut(at..at + length))
                .ok_or_else(|| io::Error::other("direct personal writer status lane absent"))?
                .copy_from_slice(&lane);
        }
        if at == 0 && length == 4 {
            let hp = i32::from_le_bytes(
                lane.as_slice()
                    .try_into()
                    .map_err(|_| io::Error::other("direct HP lane is not a word"))?,
            ) as u32;
            for actor in &mut self.battle.characters {
                if actor.hp_writable && owners.contains(&actor.actor) {
                    actor.hp = hp;
                }
            }
        }
        Ok(())
    }

    pub(super) fn cleanup_field_equipment_effects(&mut self) -> io::Result<()> {
        let Some(manager) = self
            .special_effects
            .as_mut()
            .filter(|manager| manager.equipment_owned)
        else {
            return Ok(());
        };
        for owner in &mut manager.owners {
            let mut next = 0u32;
            let pointers = owner
                .elements
                .iter()
                .map(|element| {
                    if element.id == 0 {
                        None
                    } else {
                        next += 1;
                        Some(next)
                    }
                })
                .collect::<Vec<_>>();
            for element in &mut owner.elements {
                if matches!(element.id, 0x2036 | 0xc036) && element.runtime[1] != 0 {
                    element.runtime[1] = pointers
                        .get((element.runtime[1] - 1) as usize)
                        .ok_or_else(|| {
                            io::Error::other("field AutoCure pointer is outside its owner")
                        })?
                        .unwrap_or(0);
                }
            }
            // Field Abort/status Finish producers execute inverse callbacks
            // synchronously before id0. Only list reclamation is deferred.
            owner.elements.retain(|element| element.id != 0);
        }
        manager.owners.retain(|owner| !owner.elements.is_empty());
        Ok(())
    }

    pub(crate) fn initialize_fresh_equipment_effects(
        &mut self,
        assets: &mut dyn super::EventAssets,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        use crate::game_state::SeedSource;
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        if !matches!(
            seed.provenance.source,
            SeedSource::FreshR1
                | SeedSource::DebugR2
                | SeedSource::NewGame
                | SeedSource::NormalSave
        ) {
            return Ok(());
        }
        self.require_field_effect_context()?;
        let Some(skill_parameters) = assets.equipment_skill_effects()? else {
            return if seed.provenance.source == SeedSource::NormalSave {
                Err(io::Error::other(
                    "P24 ordinary Continue requires source skill parameters",
                ))
            } else {
                Ok(())
            };
        };
        let mut state = seed.state.clone();
        state.config.set_world_clock(self.map.world_clock);
        let table = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )?;
        let mut effects = SpecialEffectCollection {
            owners: Vec::new(),
            equipment_owned: true,
            run_halt: 0,
            hunter_count: 0,
            kick_count: 0,
            avoid_count: 0,
            skill_parameters,
        };
        let forms = super::person_form::PersonForms::new(
            self.build,
            assets,
            seed.resources.item_parameters.clone(),
        );
        let mut host = FieldEffectHost::new(Some(random), Some(forms));
        for character in state.config.party().into_iter().filter(|c| *c != 0) {
            effects.install_character_equipment(
                &mut state,
                u32::from(character),
                &table,
                &mut host,
            )?;
        }
        let written = host.written_form();
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = Some(effects);
        self.publish_person_form(written);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/equipment_effects/tests.rs"]
mod tests;
