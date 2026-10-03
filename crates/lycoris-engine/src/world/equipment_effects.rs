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
    let mut delta = distance - f32::from_bits(effect.runtime[0]);
    effect.runtime[0] = distance.to_bits();
    if delta < 0.0 {
        delta = distance;
    }
    let accumulated = f32::from_bits(effect.runtime[1]) + delta;
    effect.runtime[1] = accumulated.to_bits();
    if accumulated < f32::from_bits(effect.value) {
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

/// All branches admitted here have been followed through their USA vtables.
/// Pure battle effects still have live field records; no battle application is
/// claimed by retaining them. Unowned field Run/Init classes remain refused.
pub(super) fn supported(id: u32) -> bool {
    if super::status_effects::is_status(id) {
        return true;
    }
    let low = id & 0xfff;
    match id >> 12 {
        5 => matches!(low, 1..=9 | 0x14),
        2 => matches!(low, 0x19..=0x1d | 0x1f..=0x20 | 0x23..=0x24 | 0x26..=0x29 | 0x37 | 0x39 |
            0x3b..=0x3c | 0x3e..=0x45 | 0x49..=0x4e | 0x58 | 0x6c | 0x71..=0x78 | 0x82),
        12 => matches!(low, 0x18..=0x1d | 0x1f..=0x20 | 0x23..=0x24 | 0x26..=0x29 |
            0x36..=0x37 | 0x3e..=0x3f | 0x49..=0x4e | 0x58 | 0x62..=0x70 | 0x81),
        _ => false,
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
        if character >= 305 {
            return Err(io::Error::other("P24 external effect Finish is unowned"));
        }
        let records: Vec<_> = self
            .for_character(character, 0)
            .into_iter()
            .flat_map(|o| o.elements.iter())
            .filter(|e| e.id != 0 && (id == 0 || e.id & 0xffff == id))
            .take(if id == 0 { usize::MAX } else { 1 })
            .map(|e| (e.id, e.value))
            .collect();
        // Refuse an unknown Finish before applying any earlier record.
        for &(effect, value) in &records {
            if !self.equipment_owned || !supported(effect) || (effect == 0x2082 && value != 0) {
                return Err(io::Error::other(format!(
                    "P24 unowned field Finish {effect:#06x}"
                )));
            }
        }
        for (effect, value) in records {
            self.abort_equipment_effect(state, character, effect, value)?;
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
        if !(2..8).contains(&(id >> 12)) {
            for category in [0, 0x1000, 0x9000, 0xb000] {
                self.abort_field_id(state, character, category | (id & 0xfff))?;
            }
        }
        Ok(())
    }

    pub(super) fn install_character_equipment(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        table: &lycoris_formats::item_parameters::ItemParameters<'_>,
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
        if status > 9 {
            return Err(io::Error::other("P24 saved status outside owned1..9"));
        }
        for (id, value) in effects {
            self.execute_equipment_effect(state, character, id, value)?;
        }
        if status != 0 {
            state.people.get_mut(character).unwrap().prefix_mut()[0x54] = 0;
            self.execute_equipment_effect(
                state,
                character,
                0x9000 | u32::from(status),
                (-1f32).to_bits(),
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
        if skill != 0 && rank != 0 {
            let row = self
                .skill_parameters
                .get(usize::from(skill - 1))
                .ok_or_else(|| io::Error::other("P24 skill effect source row absent"))?;
            let value = *row
                .get(usize::from(rank))
                .ok_or_else(|| io::Error::other("P24 skill rank outside native table"))?;
            let id = (row[0] & 0xfff) | 0xc000;
            self.execute_equipment_effect(state, character, id, value)?;
        }
        Ok(())
    }

    pub(super) fn execute_equipment_effect(
        &mut self,
        state: &mut PersistentGameState,
        character: u32,
        id: u32,
        value: u32,
    ) -> io::Result<()> {
        if id == 0 {
            return Ok(());
        }
        if !self.equipment_owned
            || !supported(id)
            || (id == 0x2082 && value != 0)
            || state.flags.get(220)
        {
            return Err(io::Error::other(format!(
                "P24 unowned equipment effect {id:#06x} (field owner required)"
            )));
        }
        if super::status_effects::is_status(id) {
            return self.execute_status(state, character, id, value);
        }
        self.replace_field_categories(state, character, id)?;
        let low = id & 0xfff;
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
        }
        let index = self
            .owners
            .iter()
            .position(|owner| {
                owner.character == character && (character < 305 || owner.variant == 0)
            })
            .unwrap_or_else(|| {
                self.owners.push(CharacterEffects {
                    character,
                    variant: 0,
                    elements: Vec::new(),
                });
                self.owners.len() - 1
            });
        self.owners[index].elements.push(element);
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
        if id == 0 {
            return Ok(());
        }
        if !self.equipment_owned
            || !supported(id)
            || (id == 0x2082 && value != 0)
            || state.flags.get(220)
        {
            return Err(io::Error::other(format!(
                "P24 unowned equipment effect removal {id:#06x}"
            )));
        }
        let Some(owner) = self
            .owners
            .iter_mut()
            .find(|o| o.character == character && (character < 305 || o.variant == 0))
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

impl super::World {
    /// USA level2 task, after Scene's clock update and before SceneAfter's script.
    /// Battle lifetimes and query-only imported managers are not owned here.
    pub(crate) fn run_field_equipment_effects(
        &mut self,
        flags: &crate::flags::EventFlags,
        assets: &mut dyn super::EventAssets,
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
                        self.run_person_form_equipment(assets)?;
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
        let effects = self.special_effects.as_mut().unwrap();
        // USA2E4B48 cleanup is unconditional, even while paused or halted.
        for owner in &mut effects.owners {
            owner.elements.retain(|effect| effect.id != 0);
        }
        effects.owners.retain(|owner| !owner.elements.is_empty());
        Ok(())
    }

    pub(crate) fn initialize_fresh_equipment_effects(
        &mut self,
        assets: &mut dyn super::EventAssets,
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
            skill_parameters,
        };
        for character in state.config.party().into_iter().filter(|c| *c != 0) {
            effects.install_character_equipment(&mut state, u32::from(character), &table)?;
        }
        self.session_seed.as_mut().unwrap().state = state;
        self.special_effects = Some(effects);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/equipment_effects/tests.rs"]
mod tests;
