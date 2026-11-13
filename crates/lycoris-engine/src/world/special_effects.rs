use super::World;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpecialEffectElement {
    pub id: u32,

    pub value: u32,
    /// Class-owned fields: applied amount, or the two field Run counters.
    pub runtime: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CharacterEffects {
    pub character: u32,
    pub variant: u32,
    pub elements: Vec<SpecialEffectElement>,
}

/// An installed live manager. Producers must supply actual active elements;
/// Field D5 cleanup owns aborting these elements; combat producers remain separate.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SpecialEffectCollection {
    pub owners: Vec<CharacterEffects>,
    /// False for older query-only fixture owners; they cannot accept mutations.
    pub equipment_owned: bool,
    /// The manager's run halt, zero at start. Distinct from camp halts.
    pub run_halt: u8,
    /// The hunter effect's global count, retained by the single owned field
    /// manager. Zero at start, not recomputed from elements or flag 914.
    pub hunter_count: i32,
    /// The kick-sound and symbol-avoid effects' global counts, retained like
    /// `hunter_count`.
    pub kick_count: i32,
    pub avoid_count: i32,
    pub skill_parameters: Vec<[u32; 6]>,
}

impl SpecialEffectCollection {
    /// Item consumption's recovery. It aborts the first match of
    /// 0016,1016,9016,B016 before changing HP. Their Finish owners are not
    /// admitted here: any matching live record refuses the entire batch.
    pub(super) fn prepare_camp_recovery_9016(
        &self,
        people: &crate::personal::PersonalStore,
        targets: &[u32],
        amount: i32,
    ) -> std::io::Result<Vec<super::camp_item_use::CampUseHpPatch>> {
        use super::camp_item_use::{CampUseHpPatch, CampUseLife};
        let fail = |message| std::io::Error::new(std::io::ErrorKind::Unsupported, message);
        if !self.equipment_owned {
            return Err(fail(
                "P24 recovery requires the owned ordinary field manager",
            ));
        }
        if self
            .owners
            .iter()
            .any(|owner| owner.elements.iter().any(|e| e.id == 0x2082))
        {
            return Err(fail("P24 recovery overlaps an active personal-form owner"));
        }
        let mut patches = Vec::with_capacity(targets.len());
        for &character in targets {
            if !(1..305).contains(&character)
                || patches
                    .iter()
                    .any(|p: &CampUseHpPatch| p.character == character)
            {
                return Err(fail(
                    "P24 recovery target has no unique ordinary personal owner",
                ));
            }
            if let Some(owner) = self.for_character(character, 0) {
                for id in [0x0016, 0x1016, 0x9016, 0xb016] {
                    if owner.elements.iter().any(|e| e.id & 0xffff == id) {
                        return Err(fail("P24 recovery cleanup Finish for low16 is unowned"));
                    }
                }
                if owner.elements.iter().any(|e| e.id == 0x2078) {
                    return Err(fail("P24 recovery overlaps a walking HP writer"));
                }
            }
            let life = CampUseLife::from_prefix(
                people
                    .get(character)
                    .ok_or_else(|| fail("P24 recovery personal data is absent"))?
                    .prefix(),
            );
            patches.push(CampUseHpPatch {
                character,
                before: life.hp,
                after: life.recover(amount),
            });
        }
        Ok(patches)
    }
    pub(crate) fn fold_digest(&self, hasher: &mut lycoris_core::digest::Digest) {
        hasher.update(&[u8::from(self.equipment_owned)]);
        hasher.update(&[self.run_halt]);
        hasher.update(&self.hunter_count.to_le_bytes());
        hasher.update(&self.kick_count.to_le_bytes());
        hasher.update(&self.avoid_count.to_le_bytes());
        hasher.update(&(self.skill_parameters.len() as u64).to_le_bytes());
        for row in &self.skill_parameters {
            for v in row {
                hasher.update(&v.to_le_bytes());
            }
        }
        hasher.update(&(self.owners.len() as u64).to_le_bytes());
        for owner in &self.owners {
            hasher.update(&owner.character.to_le_bytes());
            hasher.update(&owner.variant.to_le_bytes());
            hasher.update(&(owner.elements.len() as u64).to_le_bytes());
            for e in &owner.elements {
                for v in [e.id, e.value, e.runtime[0], e.runtime[1]] {
                    hasher.update(&v.to_le_bytes());
                }
            }
        }
    }
    /// Ordinary personal characters ignore variant; other entities compare it.
    pub fn for_character(&self, character: u32, variant: u32) -> Option<&CharacterEffects> {
        self.owners.iter().find(|owner| {
            owner.character == character && (character < 305 || owner.variant == variant)
        })
    }
    /// The abort's match: a live record of the owner with this low16, or
    /// any live record for ID 0.
    pub(super) fn has_live_record(&self, owner: (u32, u32), id: u32) -> bool {
        self.for_character(owner.0, owner.1).is_some_and(|effects| {
            effects
                .elements
                .iter()
                .any(|e| e.id != 0 && (id == 0 || e.id & 0xffff == id))
        })
    }
    pub fn retained_bytes(&self) -> usize {
        self.skill_parameters.capacity() * std::mem::size_of::<[u32; 6]>()
            + self.owners.capacity() * std::mem::size_of::<CharacterEffects>()
            + self
                .owners
                .iter()
                .map(|owner| {
                    owner.elements.capacity() * std::mem::size_of::<SpecialEffectElement>()
                })
                .sum::<usize>()
    }
}

impl CharacterEffects {
    pub fn contains(&self, id: u32, mask: u32) -> bool {
        self.elements
            .iter()
            .any(|element| element.id & mask == id & mask)
    }

    pub fn shop_discount_percent(&self) -> i32 {
        self.elements
            .iter()
            .filter(|element| element.id >> 12 == 2 && element.id & 0xfff == 0x72)
            .fold(100i32, |percent, element| {
                percent.wrapping_sub(element.value as i32)
            })
    }
}

impl World {
    fn protagonist_effects(&self) -> Option<&CharacterEffects> {
        let manager = self.special_effects.as_ref()?;
        let current = self
            .session_seed
            .as_ref()
            .map_or(self.policy.current_character, |seed| {
                seed.state.config.current_character()
            });
        let actor = self.actors.get(self.actors.find(u32::from(current), 0)?)?;
        manager.for_character(actor.number, actor.packed)
    }

    pub(super) fn lottery_lucky_effect(&self) -> bool {
        self.protagonist_effects()
            .is_some_and(|effects| effects.contains(0x2071, 0xffff))
    }

    pub(super) fn shop_discount_percent(&self) -> i32 {
        self.protagonist_effects()
            .map_or(100, CharacterEffects::shop_discount_percent)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/special_effects/tests.rs"]
mod tests;

/// Effect admission and each type row's own category test, before any
/// element or immediate writer. The category table answers -1 for 3, 4, 6..8
/// and A, and for 0, 1, B and D unless config flag 220 (battle) is set. The
/// type table sends types >= 0x83 and its empty rows to -1. The grow rows and
/// the tactic row also need 220 clear; 3D and 7A..7C need it set.
pub(super) fn execute_admitted(id: u32, battle: bool) -> bool {
    let category = id >> 12;
    if matches!(category, 3 | 4 | 6..=8 | 10) || (matches!(category, 0 | 1 | 11 | 13) && !battle) {
        return false;
    }
    match id & 0xfff {
        1..=9 => matches!(category, 0 | 5 | 9 | 11 | 14),
        0x0a..=0x12 | 0x16..=0x17 => matches!(category, 0 | 9 | 11),
        0x13 => true,
        0x14 => matches!(category, 0 | 5),
        0x15 | 0x53..=0x54 => category == 1,
        0x18 => matches!(category, 1 | 12),
        0x19 | 0x6c | 0x23..=0x24 | 0x26..=0x29 | 0x36..=0x37 | 0x3e..=0x3f | 0x49..=0x4b => {
            matches!(category, 2 | 12)
        }
        0x1d => matches!(category, 0 | 2),
        0x1b => matches!(category, 0 | 2 | 11 | 13),
        0x58 => matches!(category, 2 | 11 | 13),
        0x1c | 0x20 => matches!(category, 0 | 2 | 12),
        0x1a | 0x1f => matches!(category, 0 | 2 | 11 | 12),
        0x2c | 0x2e..=0x31 | 0x33..=0x34 | 0x56 => category == 9 && !battle,
        0x38 | 0x5c => category == 9,
        0x39 => matches!(category, 2 | 11 | 13),
        0x3d => category == 11 || (category == 9 && battle),
        0x4c => matches!(category, 2 | 12..=14),
        0x4d => matches!(category, 2 | 12 | 13),
        0x4e => matches!(category, 2 | 12 | 14),
        0x59 | 0x5f => category == 11,
        0x5a => matches!(category, 0 | 11),
        0x5b => category == 0,
        0x5d..=0x5e | 0x60..=0x61 => category == 14,
        0x62..=0x70 | 0x81 => category == 12,
        0x7a..=0x7c => category == 9 && battle,
        0x80 => matches!(category, 2 | 13 | 14),
        0x3b..=0x3c | 0x40..=0x45 | 0x71..=0x79 | 0x7d..=0x7e | 0x82 => category == 2,
        _ => false,
    }
}

/// Config flags the field effect owner writes: the hunter effect's 0x392, the
/// kick-sound effect's 0x378/0x379, the symbol-avoid effect's 0x1CB and the
/// tactic row's 0x3B6..0x3E7. The live interpreter owns their view,
/// so every caller of the field owner mirrors them like global 52.
pub(crate) fn field_effect_flags() -> impl Iterator<Item = u32> {
    [914, 0x378, 0x379, 0x1cb]
        .into_iter()
        .chain(0x3b6..0x3b6 + 0x32)
}

impl World {
    /// Command 0xD5: optional executor, optional target, then literal value.
    pub(super) fn special_effect_command(
        &mut self,
        assets: &mut dyn super::EventAssets,
        command: &crate::commands::DecodedCommand,
        mut values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> std::io::Result<bool> {
        if command.opcode != 0xd5 {
            return Ok(false);
        }
        if self.battle.active()
            && self.battle_special_effect_command(assets, command, values.as_deref_mut())?
        {
            return Ok(true);
        }
        let id = command.word(0)?;
        let abort = command.argument & 0x80 != 0;
        let battle_flag = values.as_ref().is_some_and(|v| v.flags().get(220));
        // Execution answers -1 before any element exists and the command
        // ignores it, whatever the characters resolve to.
        if !abort && !execute_admitted(id, battle_flag) {
            self.executed();
            return Ok(true);
        }
        let mut locals = crate::event_values::ScriptValues {
            local: [0; 10],
            mode: 0,
        };
        if let Some(v) = values.as_mut() {
            for (i, local) in locals.local.iter_mut().enumerate() {
                *local = v.get(1000 + i as i32)?;
            }
        }
        let defaults = crate::defaults::ScriptDefaults {
            status: 0,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            object_name: [0; 16],
        };
        let mut offset = 1;
        let mut resolve = |bit| -> std::io::Result<(u32, u32)> {
            let raw = if command.argument & bit != 0 {
                let raw = command.word(offset)?;
                offset += 1;
                raw
            } else {
                u32::from(defaults.character) | (u32::from(defaults.variant) << 16)
            };
            crate::abstraction::character(
                raw & 0xffff,
                (raw >> 16) & 255,
                &defaults,
                &locals,
                |n| self.resolve_inventory_character(n),
                // 9950..9952 name an equipment holder; 9970/9971 the default
                // person's stored words.
                |number| {
                    let pair = match number {
                        9950..=9952 => self
                            .equipment_reference(number, (defaults.character, defaults.variant))?,
                        _ => self
                            .person_attachment_reference(number, defaults.character)
                            .ok_or_else(|| {
                                std::io::Error::other(
                                    "special-effect attachment reference unavailable",
                                )
                            })?,
                    };
                    Ok((u32::from(pair.0), u32::from(pair.1)))
                },
            )
        };
        let executor = resolve(1)?;
        let target = resolve(2)?;
        // A missing manager is skipped after character resolution.
        if self.special_effects.is_none() {
            self.executed();
            return Ok(true);
        }
        // An abort with no live match runs no Finish and reads no battle or
        // life state, whatever config 220 or the battle task say.
        if abort
            && !self
                .special_effects
                .as_ref()
                .is_some_and(|manager| manager.has_live_record(executor, id))
        {
            self.executed();
            return Ok(true);
        }
        if battle_flag {
            // Every admitted row and every Finish under config 220 resolves
            // its battle character through the battle code; without a battle
            // task that code is not loaded, so the behaviour is undefined.
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "IN01",
                "D5 with config flag 220 and no battle task resolves its battle character through battle code that is not loaded",
                self.tick(),
            )
            .into_error());
        }
        self.require_field_effect_context()?;
        // The guard owns rollback before any staged writer can observe HP;
        // post-write equality cannot establish that a lease was not bypassed.
        self.require_camp_use_write_access(
            if id == 0x2082 {
                None
            } else {
                Some(if abort { executor.0 } else { target.0 })
            },
            "D5 effect writer",
        )?;
        let mut staged = self.clone();
        if let Some(seed) = staged.session_seed.as_mut() {
            seed.state.config.set_world_clock(staged.map.world_clock);
            if let Some(v) = values.as_deref_mut() {
                seed.state.set_hero_speed_setting(v.get(52)? as i32);
                for flag in field_effect_flags() {
                    seed.state.set_config_event_flag(flag, v.flags().get(flag));
                }
            }
        }
        if abort {
            staged.abort_field_special_effect(executor, id)?;
        } else {
            let value = command.word(offset)?;
            if id == 0x2082 && matches!(value, 1 | 2) {
                let random = values.as_deref_mut().map(|v| v.shared_random());
                staged.apply_person_form_effect(assets, executor.0, value, random)?;
            } else {
                // The whole field effect execution, keyed on the target
                // number and instance.
                let effects = staged
                    .special_effects
                    .as_mut()
                    .filter(|e| e.equipment_owned)
                    .ok_or_else(|| {
                        std::io::Error::other("P24 field installation requires shared owner")
                    })?;
                let state = &mut staged
                    .session_seed
                    .as_mut()
                    .ok_or_else(|| std::io::Error::other("P24 effect life data absent"))?
                    .state;
                // Only 2082 (above) reaches the person forms from a script.
                let random = values.as_deref_mut().map(|v| v.shared_random());
                let mut host = super::equipment_effects::FieldEffectHost::new(random, None);
                effects.execute_field_effect(state, target, id, value, &mut host)?;
            }
        }
        if let (Some(v), Some(seed)) = (values.as_deref_mut(), staged.session_seed.as_ref()) {
            v.set(52, seed.state.global_values[52]);
            for flag in field_effect_flags() {
                v.set_flag(flag, seed.state.flags.get(flag));
            }
        }
        *self = staged;
        self.executed();
        Ok(true)
    }

    fn abort_field_special_effect(&mut self, owner: (u32, u32), id: u32) -> std::io::Result<()> {
        self.require_field_effect_context()?;
        let Some(manager) = self.special_effects.as_mut() else {
            return Ok(());
        };
        if manager.equipment_owned {
            let state = &mut self
                .session_seed
                .as_mut()
                .ok_or_else(|| std::io::Error::other("P24 effect Finish life data absent"))?
                .state;
            return manager.abort_field_owner_id(state, owner, id);
        }
        let owned = manager.equipment_owned;
        let Some(effects) = manager
            .owners
            .iter_mut()
            .find(|e| e.character == owner.0 && (owner.0 < 305 || e.variant == owner.1))
        else {
            return Ok(());
        };
        for effect in &mut effects.elements {
            if effect.id != 0 && (id == 0 || effect.id & 0xffff == id) {
                if !super::status_effects::is_status(effect.id)
                    || (!owned && effect.id & 0xfff == 8)
                {
                    return Err(std::io::Error::other(
                        "P24 status Finish requires qualified ownership",
                    ));
                }
                if let Some(seed) = self.session_seed.as_mut() {
                    super::status_effects::finish_status(effect, &mut seed.state, owner.0);
                }
                effect.id = 0;
                if id != 0 {
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/special_effects/field_cleanup_tests.rs"]
mod field_cleanup_tests;
