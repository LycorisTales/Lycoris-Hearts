//! Shared native party mutations for Command18 and event-party windows.
use super::World;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PartyMutation {
    Add {
        character: u32,
        protected: bool,
    },
    Release {
        character: u32,
        compact: bool,
        force: bool,
    },
    ReleaseAll {
        keep_current: bool,
    },
    Selection([u16; 5]),
    Current(u32),
    Active(u32),
}

impl World {
    /// `random` is the global Random 1239F0 an installed item's Execute can
    /// draw; `assets` answers the 2082 forms' text owner.
    pub fn apply_party_mutation(
        &mut self,
        mutation: PartyMutation,
        assets: &mut dyn super::EventAssets,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<i32> {
        // Every native path writes the config block at Radi+164 (+830..+848);
        // an unseeded run has no such block, so this is port policy only.
        let Some(seed) = self.session_seed.as_ref() else {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL07",
                "party mutation requires persistent config",
                self.tick(),
            )
            .into_error());
        };
        // Preview the native refusal before asking for side effects: duplicate,
        // missing and protected records must stay harmless even with a manager.
        let mut config = seed.state.config.clone();
        config.set_world_clock(self.map.world_clock);
        let result = match mutation {
            PartyMutation::Add {
                character,
                protected,
            } => config.add_party(character, protected),
            PartyMutation::Release {
                character,
                compact,
                force,
            } => config.release_party(character, compact, force),
            PartyMutation::ReleaseAll { keep_current } => {
                config.release_all_party(keep_current);
                0
            }
            PartyMutation::Selection(party) => {
                config.reflect_party_selection(party);
                0
            }
            PartyMutation::Current(character) => {
                if character < 305 {
                    config.set_current_character(character as u16);
                }
                0
            }
            PartyMutation::Active(character) => {
                config.set_active_party_member(character);
                0
            }
        };
        let has_effect_call = result >= 0
            && match mutation {
                PartyMutation::Add { .. } => true,
                PartyMutation::Release { .. } => true,
                PartyMutation::ReleaseAll { .. } | PartyMutation::Selection(_) => {
                    config.party_words() != seed.state.config.party_words()
                }
                _ => false,
            };
        // AddParty 277490..2774A4 and ReleaseParty 277320..277338 call the
        // manager whenever gpCharaManager+60 is set; its own Execute/Abort
        // owners decide each record, so there is no up-front refusal here.
        let battle_context = self.application.task_readiness(4) == 4 || seed.state.flags.get(220);
        if has_effect_call && battle_context {
            let before = seed.state.config.party();
            let after = config.party();
            // Installation remains a distinct native operation. Preflight it
            // before removing anything in a mixed replacement transaction.
            if after.into_iter().any(|c| c != 0 && !before.contains(&c)) {
                self.require_field_effect_context()?;
            }
            // Finish updates live parameters, revisions and deferred controls
            // as well as personal data. Roll all of those back on refusal.
            let state_before = seed.state.clone();
            let effects_before = self.special_effects.clone();
            let battle_before = self.battle.clone();
            for character in before.into_iter().filter(|c| *c != 0 && !after.contains(c)) {
                if let Err(error) = self.battle_finish_party_effects(u32::from(character)) {
                    self.session_seed.as_mut().unwrap().state = state_before;
                    self.special_effects = effects_before;
                    self.battle = battle_before;
                    return Err(error);
                }
            }
            let state = &self.session_seed.as_ref().unwrap().state;
            config.set_hero_speed_setting(state.config.hero_speed_setting());
            for flag in super::special_effects::field_effect_flags() {
                config.set_event_flag(flag, state.flags.get(flag));
            }
        } else if has_effect_call && let Some(mut effects) = self.special_effects.clone() {
            self.require_field_effect_context()?;
            let mut state = seed.state.clone();
            state.config.set_world_clock(self.map.world_clock);
            let before = state.config.party();
            let after = config.party();
            let table = lycoris_formats::item_parameters::ItemParameters::parse(
                &seed.resources.item_parameters,
                1024,
            )?;
            for character in before.into_iter().filter(|c| *c != 0 && !after.contains(c)) {
                let elements = effects
                    .for_character(u32::from(character), 0)
                    .map(|o| o.elements.clone())
                    .unwrap_or_default();
                for e in elements.into_iter().filter(|e| e.id != 0) {
                    effects.abort_equipment_effect(
                        &mut state,
                        u32::from(character),
                        e.id,
                        e.value,
                    )?;
                }
            }
            // AddParty's SetItemEquipmentSpecialEffect 2DFA70 shares the
            // global Random and the 2082 forms with every Execute caller.
            let mut host = self.field_effect_host(assets, random);
            for character in after.into_iter().filter(|c| *c != 0 && !before.contains(c)) {
                effects.install_character_equipment(
                    &mut state,
                    u32::from(character),
                    &table,
                    &mut host,
                )?;
            }
            let written = host.written_form();
            // Effects can also write config: USA SpeedUp changes +0x4E0.
            // Retain that staged result when publishing the party selection.
            config.set_hero_speed_setting(state.config.hero_speed_setting());
            for flag in super::special_effects::field_effect_flags() {
                config.set_event_flag(flag, state.flags.get(flag));
            }
            self.session_seed.as_mut().unwrap().state = state;
            self.special_effects = Some(effects);
            self.publish_person_form(written);
        }
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.config = config;
            self.policy.current_character = seed.state.config.current_character();
        }
        Ok(result)
    }

    pub fn apply_event_party(
        &mut self,
        action: crate::message::event_party::Action,
        assets: &mut dyn super::EventAssets,
        mut random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        use crate::message::event_party::Action;
        let Some(seed) = self.session_seed.as_ref() else {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "WG01",
                "event party needs persistent config",
                self.tick(),
            )
            .into_error());
        };
        let before_state = seed.state.clone();
        let before_effects = self.special_effects.clone();
        let before_battle = self.battle.clone();
        let before = before_state.config.clone();
        let current = before.current_character();
        let outcome = (|| {
            match action {
                Action::InOut {
                    incoming,
                    outgoing,
                    force,
                } => {
                    if outgoing != 0 {
                        self.apply_party_mutation(
                            PartyMutation::Release {
                                character: u32::from(outgoing),
                                compact: true,
                                force,
                            },
                            &mut *assets,
                            random.as_deref_mut(),
                        )?;
                    }
                    if incoming != 0 {
                        self.apply_party_mutation(
                            PartyMutation::Add {
                                character: u32::from(incoming),
                                protected: force,
                            },
                            &mut *assets,
                            random.as_deref_mut(),
                        )?;
                    }
                }
                Action::Breakup { force: true } => {
                    self.apply_party_mutation(
                        PartyMutation::ReleaseAll { keep_current: true },
                        &mut *assets,
                        random.as_deref_mut(),
                    )?;
                }
                Action::Breakup { force: false } => {
                    let mut captured = [0; 4];
                    for (slot, id) in before
                        .party()
                        .into_iter()
                        .take(4)
                        .take_while(|id| *id != 0)
                        .enumerate()
                    {
                        captured[slot] = id;
                    }
                    for id in captured {
                        if id != current {
                            self.apply_party_mutation(
                                PartyMutation::Release {
                                    character: u32::from(id),
                                    compact: true,
                                    force: false,
                                },
                                &mut *assets,
                                random.as_deref_mut(),
                            )?;
                        }
                    }
                }
            }
            Ok(())
        })();
        if outcome.is_err() {
            self.session_seed.as_mut().unwrap().state = before_state;
            self.special_effects = before_effects;
            self.battle = before_battle;
            self.policy.current_character = current;
        }
        outcome
    }

    pub(super) fn party_command(
        &mut self,
        assets: &mut dyn super::EventAssets,
        command: &crate::commands::DecodedCommand,
        mut values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let mut locals = crate::event_values::ScriptValues {
            local: [0; 10],
            mode: 0,
        };
        if let Some(values) = values.as_mut() {
            for (i, local) in locals.local.iter_mut().enumerate() {
                *local = values.get(1000 + i as i32)?;
            }
        }
        let defaults = crate::defaults::ScriptDefaults {
            status: 0,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            object_name: [0; 16],
        };
        let (character, _) = crate::abstraction::character(
            command.word(0)? & 0xffff,
            0,
            &defaults,
            &locals,
            |code| self.resolve_inventory_character(code),
            // USA Command_18 2CBA78 uses GetAbstractionCharacterNumber
            // 2C7840: 9950..9952 name an equipment holder (2C7898..2C7970),
            // 9970/9971 the default person's +350 words (2C79A8..2C7A6C).
            |code| {
                let pair = match code {
                    9950..=9952 => {
                        self.equipment_reference(code, (defaults.character, defaults.variant))?
                    }
                    _ => self
                        .person_attachment_reference(code, defaults.character)
                        .ok_or_else(|| {
                            io::Error::other("party attachment reference unavailable")
                        })?,
                };
                Ok((u32::from(pair.0), u32::from(pair.1)))
            },
        )?;
        if character == 0 || (character >= 305 && command.argument & 3 != 3) {
            self.executed();
            return Ok(());
        }
        let flag = command.argument & 0x80 != 0;
        let mutation = match command.argument & 3 {
            0 => PartyMutation::Release {
                character,
                compact: true,
                force: flag,
            },
            1 => PartyMutation::Add {
                character,
                protected: flag,
            },
            2 => PartyMutation::Current(character),
            _ => PartyMutation::Active(character),
        };
        if let (Some(values), Some(seed)) = (values.as_deref_mut(), self.session_seed.as_mut()) {
            seed.state.set_hero_speed_setting(values.get(52)? as i32);
            for number in super::special_effects::field_effect_flags() {
                seed.state
                    .set_config_event_flag(number, values.flags().get(number));
            }
        }
        let random = values.as_deref_mut().map(|v| v.shared_random());
        self.apply_party_mutation(mutation, assets, random)?;
        if let (Some(values), Some(seed)) = (values.as_deref_mut(), self.session_seed.as_ref()) {
            values.set(52, seed.state.global_values[52]);
            for number in super::special_effects::field_effect_flags() {
                values.set_flag(number, seed.state.flags.get(number));
            }
        }
        self.executed();
        Ok(())
    }
}
