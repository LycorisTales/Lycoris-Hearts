use super::World;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecialEffectElement {
    pub id: u32,

    pub value: u32,
    /// Class-owned USA fields: applied amount, or the two field Run counters.
    pub runtime: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterEffects {
    pub character: u32,
    pub variant: u32,
    pub elements: Vec<SpecialEffectElement>,
}

/// An installed live manager. Producers must supply actual active elements;
/// Field D5 cleanup owns aborting these elements; combat producers remain separate.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecialEffectCollection {
    pub owners: Vec<CharacterEffects>,
    /// False for older query-only fixture owners; they cannot accept mutations.
    pub equipment_owned: bool,
    /// USA manager+34, initialized to zero at2843AC. Distinct from camp halts.
    pub run_halt: u8,
    /// USA overlay-global380BE0, retained by the single owned field manager.
    /// Zeroed with the overlay BSS, not recomputed from elements or flag914.
    pub hunter_count: i32,
    pub skill_parameters: Vec<[u32; 6]>,
}

impl SpecialEffectCollection {
    /// USA ItemConsumeEffect -> P24 recovery. Native aborts the first match
    /// of 0016,1016,9016,B016 before changing HP. Their Finish owners are not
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
    pub(crate) fn fold_digest(&self, hasher: &mut lycoris_core::sha256::Sha256) {
        hasher.update(&[u8::from(self.equipment_owned)]);
        hasher.update(&[self.run_halt]);
        hasher.update(&self.hunter_count.to_le_bytes());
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

impl World {
    /// USA CommandD5 2DB3B0: optional executor, optional target, then literal value.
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
        if abort && id != 0 && !super::equipment_effects::supported(id) {
            return Ok(false);
        }
        if !abort && id != 0x9013 && !super::equipment_effects::supported(id) {
            return Ok(false);
        }
        if values.as_ref().is_some_and(|v| v.flags().get(220)) {
            return Err(std::io::Error::other(
                "P24 battle effect execution is unowned",
            ));
        }
        self.require_field_effect_context()?;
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
                |_| {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::Unsupported,
                        "special-effect external character owner unavailable",
                    ))
                },
            )
        };
        let executor = resolve(1)?;
        let target = resolve(2)?;
        // USA skips a missing manager after character resolution.
        if self.special_effects.is_none() {
            self.executed();
            return Ok(true);
        }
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
                seed.state.set_config_event_flag(914, v.flags().get(914));
            }
        }
        if abort {
            staged.abort_field_special_effect(executor, id)?;
        } else {
            let value = command.word(offset)?;
            if id == 0x2082 && value != 0 {
                staged.apply_person_form_effect(assets, executor.0, value)?;
            } else if id == 0x9013 {
                for low in 1..10 {
                    for category in [0, 0x9000, 0xb000, 0xe000] {
                        staged.abort_field_special_effect(target, category | low)?;
                    }
                }
            } else {
                if target.0 >= 305 {
                    return Err(std::io::Error::other(
                        "P24 external effect installation is unowned",
                    ));
                }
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
                effects.execute_equipment_effect(state, target.0, id, value)?;
            }
        }
        if let (Some(v), Some(seed)) = (values.as_deref_mut(), staged.session_seed.as_ref()) {
            v.set(52, seed.state.global_values[52]);
            v.set_flag(914, seed.state.flags.get(914));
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
            return manager.abort_field_id(state, owner.0, id);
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
