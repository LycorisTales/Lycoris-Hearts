//! Equipment-effect ownership used by the field camp: executing and aborting
//! effects, parameter raises, and applying an item's equipment effects.
//! Battle activation is a separate owner.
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
/// Signed add, the ceiling first, then the zero floor.
fn recover_hp(p: &mut PersonalData, gain: i32) {
    let limit = hp_ceiling(p);
    let hp = i32_at(p, 0).wrapping_add(gain);
    let hp = if limit < hp { limit } else { hp.max(0) };
    p.prefix_mut()[0..4].copy_from_slice(&hp.to_le_bytes());
}
/// Signed halfword add, >=1000 stores 999, <0 stores 0.
fn raise_stat(p: &mut PersonalData, offset: usize, amount: i32) {
    let stat = i16_at(p, offset).wrapping_add(amount);
    let stat = if stat >= 1000 { 999 } else { stat.max(0) };
    p.prefix_mut()[offset..offset + 2].copy_from_slice(&(stat as i16).to_le_bytes());
}

/// The day/night transition shared by Init and Run. Runtime is the full stored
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

/// Finish observes the latch, not the current clock window.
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

/// HP recovery while walking. Runtime floats are previous hero distance and the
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

/// The field effect execution handles this form: the category check rejects it
/// with flag 220 clear, it is an immediate row, or it creates a class handled here.
pub(super) fn supported(id: u32) -> bool {
    !super::special_effects::execute_admitted(id, false) || field_immediate(id) || owned_class(id)
}

/// Field rows that write at once and create no element.
fn field_immediate(id: u32) -> bool {
    matches!(id & 0xfff, 0x0a..=0x13 | 0x16 | 0x17 | 0x2c..=0x34 | 0x56 | 0x5c)
}

/// Effect classes whose field Init/Run/Finish behaviour is fully known. Pure
/// battle effects still have live field records; no battle application is
/// claimed by retaining them. Unowned field Run/Init classes remain refused.
fn owned_class(id: u32) -> bool {
    if super::status_effects::is_status(id) {
        return true;
    }
    let low = id & 0xfff;
    match id >> 12 {
        5 => matches!(low, 1..=9 | 0x14),
        // The kick sound change 79, steal-up 7D and symbol-avoid 7E inherit
        // an empty Run.
        2 => {
            matches!(low, 0x19..=0x1d | 0x1f..=0x20 | 0x23..=0x24 | 0x26..=0x29 | 0x36..=0x37 | 0x39 |
            0x3b..=0x3c | 0x3e..=0x45 | 0x49..=0x4e | 0x58 | 0x6c | 0x71..=0x79 | 0x7d..=0x7e |
            0x80 | 0x82)
        }
        // The second auto-cure-HP class: Run ends it with flag 220 clear.
        9 => low == 0x38,
        12 => matches!(low, 0x18..=0x1d | 0x1f..=0x20 | 0x23..=0x24 | 0x26..=0x29 |
            0x36..=0x37 | 0x3e..=0x3f | 0x49..=0x4e | 0x58 | 0x62..=0x70 | 0x81),
        // Script markers (D5): 5D/60/61/80 are plain base elements (Init
        // returns 0, Run and Finish are empty); 4C, 4E and 5E only store the
        // value at Init and touch the battle character, which is null in the
        // field.
        14 => matches!(low, 0x4c | 0x4e | 0x5d | 0x5e | 0x60 | 0x61 | 0x80),
        _ => false,
    }
}

/// Globals the field effect execution reaches outside the manager and its
/// life data. Category C skill rows reach neither.
#[derive(Default)]
pub(super) struct FieldEffectHost<'a> {
    /// The shared Random, drawn only by grow row 0x34.
    pub(super) random: Option<&'a mut crate::rng::EngineRandom>,
    /// The 2082 person-form owner of values 1 and 2.
    pub(super) forms: Option<super::person_form::PersonForms<'a>>,
}

impl<'a> FieldEffectHost<'a> {
    pub(super) fn new(
        random: Option<&'a mut crate::rng::EngineRandom>,
        forms: Option<super::person_form::PersonForms<'a>>,
    ) -> Self {
        Self { random, forms }
    }
}

impl SpecialEffectCollection {
    /// Abort with mask 0xFFFF and parameter -1: first match, or all live
    /// records for ID 0. Caller stages state/manager for atomic errors.
    pub(super) fn abort_field_id(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        id: u32,
    ) -> io::Result<()> {
        self.abort_field_owner_id(state, (character, 0), id)
    }

    /// Abort for one number/instance owner; numbers >=305 also compare the
    /// instance and have no field life data to restore.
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

    /// Equipment categories 2..7 stack; other categories remove one 0/1/9/B
    /// record in that exact order before Init.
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
        // Each equipped item's effect word goes through the whole effect
        // execution, so the category check and the type rows may return -1
        // before any element exists.
        for (id, value) in effects {
            self.execute_equipment_effect(state, character, id, value, host)?;
        }
        if status != 0 {
            // Any saved status byte is cleared and dispatched as 0x9000|byte
            // with -1.0, e.g. 10 reaches the 0A cure row.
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

    /// The skill preview also applies the previewed skill without changing the
    /// equipped skill/progress bytes.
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
            // Category C never passes the check for the 0x34 grow row or the 2082 forms.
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
        // Disarming and swapping a skill use the manager's first masked
        // match, not a character-wide group abort.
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

    /// Effect execution on the field manager: the category check, the immediate rows,
    /// then the category tail and the class Init. `owner` is the target
    /// number and instance; numbers >=305 have no field life record, so their
    /// Init writes no life data. Only the Random-drawing 0x34 row and the
    /// 2082 forms read `host`.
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
        // Only value 0 creates the Coneria element; 1/2 transform person 45
        // below; any other value reaches the tail empty.
        if low == 0x82 && value != 0 && !matches!(value, 1 | 2) {
            return Ok(());
        }
        if !self.equipment_owned || !supported(id) || state.flags.get(220) {
            return Err(io::Error::other(format!(
                "P24 unowned equipment effect {id:#06x} (field owner required)"
            )));
        }
        if low == 0x82 && value != 0 {
            // Forms 1 / 2 rewrite literal person 45 and re-enter this manager
            // through equipping by index, then reach the category tail with
            // no element; category 2 aborts nothing there.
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
            // Runtime: the type byte, then the full amount.
            element.runtime = [[3, 2, 4, 1][(low - 0x26) as usize], value];
        }
        if matches!(id, 0x2037 | 0xc037) {
            // Set by the constructor and Init; field Run returns before reading.
            element.runtime = [(-1f32).to_bits(), value];
        }

        if id == 0xc081 {
            // Init and Finish use the full signed word, not a halfword.
            element.runtime[0] = value;
            if let Some(person) = state.people.get_mut(character) {
                for offset in [0x16, 0x1a, 0x1e, 0x22] {
                    add16(person, offset, value as i32);
                }
                add_hp(person, value as i32);
            }
        }
        if id == 0x2077 {
            // Always set the flag, then a wrapping count + 1.
            state.set_config_event_flag(914, true);
            self.hunter_count = self.hunter_count.wrapping_add(1);
        }
        if id == 0x2079 {
            // The two-bit field 0x378..0x379 takes 1, then count+1.
            state.set_config_event_flag(0x378, true);
            state.set_config_event_flag(0x379, false);
            self.kick_count = self.kick_count.wrapping_add(1);
        }
        if id == 0x207e {
            // Flag 0x1CB, then count+1.
            state.set_config_event_flag(0x1cb, true);
            self.avoid_count = self.avoid_count.wrapping_add(1);
        }
        if id == 0x207d {
            // Runtime keeps the value word for the battle start.
            element.runtime[0] = value;
        }
        if id == 0x9038 {
            // The second runtime word is -1.0; initialisation stores FLT_MAX in the first.
            element.runtime = [f32::MAX.to_bits(), (-1f32).to_bits()];
        }
        if matches!(id, 0x2023 | 0x2024 | 0xc023 | 0xc024) {
            element.runtime[0] = value;
            let clock = state.config.world_clock().current();
            update_time_window(&mut element, state.people.get_mut(character), clock);
        }
        if id == 0x2039 {
            // The amount is an unsigned halfword. The setting is additive and
            // only literal character 1 changes it, irrespective of current hero.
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
                // A parameter raise stores the amount actually applied, not merely its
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
            // A parameter raise's Init stores (s16)value before its missing
            // life-data test; no percent base or bonus write follows.
            element.runtime[0] = value as i16 as i32 as u32;
        }
        self.push_owner_element(owner, element);
        Ok(())
    }

    /// The first manager keyed on the number (and instance for numbers
    /// >=305), else a new one at the tail with this instance.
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

    /// The field arms (flag 220 clear) of the heal, grow, tactic and
    /// dumpling rows. A nonzero instance, or a number without a field record,
    /// skips the life writes.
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
            // Abort ailment(s) in categories 0/9/B/E on the target.
            let ailments = if low == 0x13 { 1..10 } else { low - 9..low - 8 };
            for ailment in ailments {
                for category in [0, 0x9000, 0xb000, 0xe000] {
                    self.abort_field_owner_id(state, owner, category | ailment)?;
                }
            }
            return Ok(());
        }
        if low == 0x56 {
            // The value's low byte below 50 sets flag 0x3B6+byte.
            if (value & 0xff) < 0x32 {
                state.set_config_event_flag(0x3b6 + (value & 0xff), true);
            }
            return Ok(());
        }
        if low == 0x5c {
            // The same parameter re-dispatched as F000|17.
            self.execute_field_effect(state, owner, (id & 0xf000) | 0x17, value, host)?;
        }
        if variant != 0 {
            return Ok(());
        }
        if low == 0x5c {
            // A party member's gauge is hero 1's personal byte 0x24.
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
            // Value times the clamped ceiling, signed /100.
            0x17 => {
                let gain = amount.wrapping_mul(hp_ceiling(person)) / 100;
                recover_hp(person, gain);
            }
            _ => {
                // Grow rows. 0x34 picks a stat below 999 by Random, or
                // Random(5)+0x2C when none is (0x2D writes nothing). Every
                // caller draws the one global Random, whether a script, an
                // equipped item or a status byte.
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
                        // Base+amount capped by the maximum, then HP only
                        // re-clamped into the new ceiling.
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

    /// Exact masked ID and the authored parameter;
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

    /// Abort finds the record before any Finish runs, so an ID with no live
    /// record (one the category check or a type row never created) is a no-op.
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
        // Only 2082 value 0 creates an element, so a 1/2 form has no record
        // for the abort to find.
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
        finish_global_effect(
            id,
            &mut self.hunter_count,
            &mut self.kick_count,
            &mut self.avoid_count,
            |flag| {
                state.set_config_event_flag(flag, false);
            },
        );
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
            // Removal also substitutes 120 for a zero setting; it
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
        effect.id = 0; // Run reclaims the finished element later.
        Ok(())
    }
}

/// A skill effect reads the value word at row base + `rank * 4` with no
/// bound: the flags hold a 3-bit rank, so ranks 6 and 7 read on into the next
/// 24-byte row.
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

    /// The level-2 task, after the scene's clock update and before the
    /// after-scene script. Battle lifetimes and query-only imported managers
    /// are not owned here. The Coneria element's Run re-enters execution, so
    /// it shares the global Random.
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
            .ok_or_else(|| io::Error::other("P24 effect Run: pause state unknown"))?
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
            // The next links are saved before the callback, and adding is tail
            // insertion. Indices remain stable until final cleanup.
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
                            // The second auto-cure-HP class's Run returns 1 with
                            // flag 220 clear; its base Finish is empty.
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

    /// One remaining field owner of the same global manager. Classes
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
                // The second auto-cure-HP class's Run ends it while flag 220
                // is clear.
                0x9038 if !interpreter.flags.get(220) => {
                    self.field_effect_runtime_mut(owner, index)?.id = 0;
                }
                // The other accepted field classes inherit no-op Run, or are
                // field-created life-span/odd-state classes whose battle hooks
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
            .ok_or_else(|| io::Error::other("field SE callback element missing"))
    }

    /// Field runtime[1] is the selected-element pointer represented by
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
                        // All Finish hooks ran before this tombstone.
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

    /// Walking HP recovery queries task 2 and direct field hero/party state,
    /// never task 4 or flag 220.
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

    /// The instance-zero status parameter borrows this exact personal lane.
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
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = Some(effects);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/equipment_effects/tests.rs"]
mod tests;

fn finish_global_effect(
    id: u32,
    hunter: &mut i32,
    kick: &mut i32,
    avoid: &mut i32,
    mut clear: impl FnMut(u32),
) {
    let (count, flags): (&mut i32, &[u32]) = match id {
        0x2077 => (hunter, &[914]),
        0x2079 => (kick, &[0x378, 0x379]),
        0x207e => (avoid, &[0x1cb]),
        _ => return,
    };
    *count = count.wrapping_sub(1);
    if *count <= 0 {
        *count = 0;
        for &flag in flags {
            clear(flag);
        }
    }
}

impl super::World {
    pub(super) fn finish_released_field_effects(
        &mut self,
        id: crate::actors::ActorId,
        mut scripts: Option<&mut crate::interpreter::Interpreter>,
    ) {
        let Some(actor) = self.actors.get(id) else {
            return;
        };
        if actor.number < 1000 {
            return;
        }
        let Some(manager) = &mut self.special_effects else {
            return;
        };
        let Some(owner) = manager
            .owners
            .iter_mut()
            .find(|row| row.character == actor.number && row.variant == actor.packed)
        else {
            return;
        };
        // These owners have no persistent person attributes. Global effect
        // counters still need their finish callbacks before the next reuse.
        for effect in &mut owner.elements {
            if effect.id == 0 {
                continue;
            }
            finish_global_effect(
                effect.id,
                &mut manager.hunter_count,
                &mut manager.kick_count,
                &mut manager.avoid_count,
                |flag| {
                    if let Some(seed) = &mut self.session_seed {
                        seed.state.set_config_event_flag(flag, false);
                    }
                    if let Some(interpreter) = scripts.as_deref_mut() {
                        interpreter.flags.set(flag, false);
                    }
                },
            );
            effect.id = 0;
        }
    }
}
