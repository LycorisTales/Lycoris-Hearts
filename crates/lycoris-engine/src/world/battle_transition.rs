use super::World;
use crate::{
    combat::setup::{AddOrderResult, BattleOrder, BattleSettings, BattleSetup},
    commands::{DecodedCommand, request::RequestOrigin},
};
use std::io;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattlePreparationCommand {
    pub command: DecodedCommand,
    pub character: u16,
    pub variant: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BattlePreparation {
    pub configuration: Option<BattlePreparationCommand>,
    pub participants: Vec<BattlePreparationCommand>,
    /// Resolved at command execution, while the originating script's locals
    /// and party references still exist. Settings are qualified only after
    /// `configuration` is present; ordinary-boot reset queries have their own
    /// authority below. Raw commands remain diagnostic data.
    pub decoded: BattleSetup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleTransitionResult {
    /// Retained for imported preview receipts from before native combat.
    Unavailable,
    Running,
    Completed(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleRequest {
    pub sequence: u64,
    pub origin: RequestOrigin,
    pub character: u16,
    pub variant: u16,
    pub alternate: bool,
    pub preparation: BattlePreparation,
    pub result: BattleTransitionResult,
}

/// Retains only the most recent boundary receipt, not an unbounded log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BattleTransition {
    pub preparation: BattlePreparation,
    pub last_request: Option<BattleRequest>,
    pub sequence: u64,
    pub native_reset_parameter_ready: bool,
    pub reaction_flag_zero: std::collections::BTreeMap<(u16, u16), bool>,
}

impl BattleTransition {
    pub fn unavailable(&self) -> bool {
        self.last_request
            .as_ref()
            .is_some_and(|request| request.result == BattleTransitionResult::Unavailable)
    }
    pub fn script_system_parameter_5(&self) -> Option<u32> {
        if self.unavailable() {
            return None;
        }
        self.preparation
            .configuration
            .as_ref()
            .map(|_| u32::from(self.preparation.decoded.settings.flags & 1))
            .or_else(|| self.native_reset_parameter_ready.then_some(1))
    }

    /// The same reset zeroes Radi+0x320..+0x32B. Field Command16 also clears
    /// the finish halfword; a preview battle request leaves its result unowned.
    pub fn script_condition_finish_word(&self) -> Option<u16> {
        if let Some(request) = &self.last_request {
            return match request.result {
                BattleTransitionResult::Unavailable => None,
                BattleTransitionResult::Running => Some(0),
                BattleTransitionResult::Completed(word) => Some(word),
            };
        }
        self.preparation
            .configuration
            .as_ref()
            .map(|_| 0)
            .or_else(|| self.native_reset_parameter_ready.then_some(0))
    }
    pub fn retained_bytes(&self) -> usize {
        fn preparation_bytes(value: &BattlePreparation) -> usize {
            value.decoded.retained_bytes()
                + value
                    .configuration
                    .as_ref()
                    .map_or(0, |v| v.command.operands.capacity() * 4)
                + value.participants.capacity() * std::mem::size_of::<BattlePreparationCommand>()
                + value
                    .participants
                    .iter()
                    .map(|v| v.command.operands.capacity() * 4)
                    .sum::<usize>()
        }
        self.reaction_flag_zero.len()
            * (std::mem::size_of::<((u16, u16), bool)>() + 4 * std::mem::size_of::<usize>())
            + preparation_bytes(&self.preparation)
            + self
                .last_request
                .as_ref()
                .map_or(0, |request| preparation_bytes(&request.preparation))
    }

    pub(crate) fn has_preparation_state(&self) -> bool {
        self.preparation != BattlePreparation::default()
            || self.last_request.is_some()
            || self.sequence != 0
            || !self.reaction_flag_zero.is_empty()
    }

    pub(crate) fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        fn command(entry: &BattlePreparationCommand, fold: &mut impl FnMut(u32)) {
            fold(u32::from(entry.character) | (u32::from(entry.variant) << 16));
            fold(entry.command.offset as u32);
            fold((entry.command.offset as u64 >> 32) as u32);
            fold(entry.command.header);
            fold(u32::from(entry.command.opcode) | (u32::from(entry.command.argument) << 8));
            fold(u32::from(entry.command.operand_count));
            fold(u32::from(entry.command.keep_going));
            fold(entry.command.operands.len() as u32);
            for &word in &entry.command.operands {
                fold(word);
            }
        }
        fn preparation(value: &BattlePreparation, fold: &mut impl FnMut(u32)) {
            value.decoded.fold_digest(&mut *fold);
            fold(u32::from(value.configuration.is_some()));
            if let Some(entry) = &value.configuration {
                command(entry, fold);
            }
            fold(value.participants.len() as u32);
            for entry in &value.participants {
                command(entry, fold);
            }
        }
        fold(self.sequence as u32);
        fold((self.sequence >> 32) as u32);
        fold(u32::from(self.native_reset_parameter_ready));
        preparation(&self.preparation, &mut fold);
        fold(u32::from(self.last_request.is_some()));
        if let Some(request) = &self.last_request {
            fold(request.sequence as u32);
            fold((request.sequence >> 32) as u32);
            fold(request.origin.tick as u32);
            fold((request.origin.tick >> 32) as u32);
            fold(request.origin.slot as u32);
            fold(u32::from(request.origin.mode));
            fold(request.origin.script);
            fold(u32::from(request.character) | (u32::from(request.variant) << 16));
            fold(u32::from(request.alternate));
            fold(match request.result {
                BattleTransitionResult::Unavailable => 0,
                BattleTransitionResult::Running => 1,
                BattleTransitionResult::Completed(word) => 0x10000 | u32::from(word),
            });
            preparation(&request.preparation, &mut fold);
        }
        fold(self.reaction_flag_zero.len() as u32);
        for (&(character, variant), &flag) in &self.reaction_flag_zero {
            fold(u32::from(character) | (u32::from(variant) << 16));
            fold(u32::from(flag));
        }
    }
}

impl World {
    pub(crate) fn capture_reaction_battle_flags(
        &mut self,
        character: u16,
        variant: u16,
        flags: &crate::flags::EventFlags,
    ) {
        self.battle_transition
            .reaction_flag_zero
            .insert((character, variant), flags.get(0));
    }

    pub(crate) fn prepare_battle_transition(
        &mut self,
        command: &DecodedCommand,
        values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let entry = BattlePreparationCommand {
            command: command.clone(),
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
        };
        match command.opcode {
            0x16 => {
                let life_flag = self.chara_put_life_flag(
                    u32::from(self.slot_defaults.0),
                    u32::from(self.slot_defaults.1),
                );
                let settings = BattleSettings::decode(command, life_flag)?;
                let preparation = &mut self.battle_transition.preparation;
                if !preparation.decoded.locked() {
                    preparation.configuration = Some(entry);
                    preparation.participants.clear();
                    self.battle.result_word = 0;
                }
                preparation.decoded.configure(settings);
                if let Some(runtime) = self.battle.runtime.as_mut() {
                    runtime.configure(settings);
                }
                // USA2CBFD8..2CC00C writes the return event even while the
                // participant/settings lock is held.
                if let Some(seed) = self.session_seed.as_mut() {
                    seed.state
                        .config
                        .set_startup_script(settings.event.file, settings.event.script);
                    seed.state.config.update_application_flag_byte(
                        2,
                        1,
                        u8::from(settings.event.enabled),
                    )?;
                }
            }
            0x17 => {
                let fallback_defaults = crate::defaults::ScriptDefaults {
                    status: 0,
                    character: self.slot_defaults.0,
                    variant: self.slot_defaults.1,
                    object_name: [0; 16],
                };
                let fallback_locals = crate::event_values::ScriptValues {
                    local: [0; 10],
                    mode: 0,
                };
                let (defaults, locals) = values
                    .as_ref()
                    .map_or((&fallback_defaults, &fallback_locals), |values| {
                        values.character_context()
                    });
                let order = BattleOrder::decode(command, self.slot_defaults, |number, variant| {
                    if values.is_none()
                        && (matches!(number, 9953..=9962) || matches!(variant, 200..=239))
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "battle participant references unavailable script locals",
                        ));
                    }
                    crate::abstraction::character(
                        number,
                        variant,
                        defaults,
                        locals,
                        |code| match code {
                            9900 if self.session_seed.is_none() => {
                                Ok(u32::from(self.policy.current_character))
                            }
                            9906 => Ok(self
                                .talk
                                .snapshot
                                .speaker
                                .map_or(code, |(_, speaker)| u32::from(speaker.character))),
                            _ if self.session_seed.is_some() => {
                                self.resolve_inventory_character(code)
                            }
                            _ => Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "battle participant requires a persistent party",
                            )),
                        },
                        |code| {
                            let resolved = match code {
                                9950..=9952 => self.equipment_reference(
                                    code,
                                    (defaults.character, defaults.variant),
                                )?,
                                9970..=9971 => self
                                    .person_attachment_reference(code, defaults.character)
                                    .ok_or_else(|| {
                                        io::Error::new(
                                            io::ErrorKind::Unsupported,
                                            "battle participant attachment is unavailable",
                                        )
                                    })?,
                                _ => {
                                    return Err(io::Error::new(
                                        io::ErrorKind::Unsupported,
                                        "battle participant reference is unavailable",
                                    ));
                                }
                            };
                            Ok((u32::from(resolved.0), u32::from(resolved.1)))
                        },
                    )
                })?;
                if matches!(
                    self.battle_transition.preparation.decoded.add(order),
                    AddOrderResult::Added { .. }
                ) {
                    self.battle_transition.preparation.participants.push(entry);
                }
                if let Some(runtime) = self.battle.runtime.as_mut() {
                    runtime.add_order(order);
                }
            }
            _ => return Ok(()),
        }
        self.executed();
        Ok(())
    }

    /// CRadiScene::ChangeGameMode owns battle entry and authored field return.
    pub(crate) fn apply_battle_transition(
        &mut self,
        origin: RequestOrigin,
        command: &DecodedCommand,
    ) -> bool {
        if command.opcode == 0x0a && command.argument & 0x3f == 1 && self.battle.active() {
            if !self.application.installed || self.session_seed.is_none() {
                self.refuse_accuracy(
                    "FL02",
                    "battle field return requires the installed application and persistent scene"
                        .to_owned(),
                );
                return true;
            }
            // ChangeGameMode2C2E64 first rejects an existing Scene+28
            // request. Only the reached background read needs qualification.
            let pending = self.battle.scene_mode != 0 || self.game_mode.pending != 0;
            let accepted = if pending {
                false
            } else {
                let Some(background) = self.background_mode_low6() else {
                    self.refuse_accuracy(
                        "FL02",
                        "battle field return has no qualified background lifecycle".to_owned(),
                    );
                    return true;
                };
                background == 0 && self.application.flags_174 & 0x0c == 0
            };
            self.field_transition_flags.push((0, accepted));
            let Some(seed) = self.session_seed.as_mut() else {
                self.refuse_accuracy(
                    "FL02",
                    "battle field return lost its persistent scene before admission".to_owned(),
                );
                return true;
            };
            seed.state.set_config_event_flag(0, accepted);
            if accepted {
                // Command_0a 2CD4F8 sets config flag 99 after an accepted change.
                seed.state.set_config_event_flag(99, true);
                self.field_transition_flags.push((99, true));
                // USA2C2F68 stores pending mode1/stage0. Its Scene task runs
                // before BattleMain, including while script8001/1 is live.
                self.battle.scene_mode = 1;
                self.game_mode.stage = 0;
                self.application.flags_174 &= !0x0c;
                self.application.flags_176 &= !0x20;
            }
            self.executed();
            return true;
        }
        if command.opcode != 0x0a || !matches!(command.argument & 0x3f, 2 | 6) {
            return false;
        }
        // USA 2C2F18..2C2F64 rejects nonzero Radi+174 bits2..3 and clears
        // config flag0. It never starts or queues combat in Step4.
        if self.map.time_transition.is_some()
            || self.application.flags_174 & 0x0c != 0
            || self.game_mode.pending != 0
            || self.battle.active()
            || self.background_mode_low6().is_some_and(|mode| mode != 0)
        {
            self.field_transition_flags.push((0, false));
            if let Some(seed) = &mut self.session_seed {
                seed.state.flags.set(0, false);
            }
            self.executed();
            return true;
        }
        self.battle_transition.sequence = self.battle_transition.sequence.wrapping_add(1);
        self.battle_transition.last_request = Some(BattleRequest {
            sequence: self.battle_transition.sequence,
            origin,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            alternate: command.argument & 0x3f == 6,
            preparation: self.battle_transition.preparation.clone(),
            result: BattleTransitionResult::Running,
        });
        let presentation = std::mem::take(&mut self.battle.presentation);
        self.battle = super::battle_runtime::BattleWorld {
            presentation,
            ..Default::default()
        };
        self.battle.runtime = Some(crate::combat::runtime::BattleRuntime::new(
            self.battle_transition.preparation.decoded.clone(),
            command.argument & 0x3f == 6,
        ));
        self.battle.scene_mode = u32::from(command.argument & 0x3f);
        self.battle_transition
            .reaction_flag_zero
            .remove(&self.slot_defaults);
        self.application.flags_174 &= !0x0c;
        self.application.flags_176 &= !0x20;
        // ChangeGameMode 2C2F80 sets flag 0, then Command_0a 2CD4F8 flag 99.
        self.field_transition_flags.push((0, true));
        self.field_transition_flags.push((99, true));
        if let Some(seed) = &mut self.session_seed {
            seed.state.set_config_event_flag(0, true);
            seed.state.set_config_event_flag(99, true);
        }
        self.note(
            lycoris_core::Severity::Info,
            "session.battle.started",
            format!("Battle requested by character {}/{} (script mode {} number {}); native combat transition admitted.",
                self.slot_defaults.0, self.slot_defaults.1, origin.mode, origin.script),
            Some(command.opcode),
        );
        self.executed();
        true
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_transition/tests.rs"]
mod tests;
