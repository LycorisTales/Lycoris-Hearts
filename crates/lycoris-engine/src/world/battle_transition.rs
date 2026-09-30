use super::World;
use crate::commands::{DecodedCommand, request::RequestOrigin};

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleTransitionResult {
    /// No combat owner is installed. This is not a victory or a defeat.
    Unavailable,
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
    pub fn script_system_parameter_5(&self) -> Option<u32> {
        if self.last_request.is_some() {
            return None;
        }
        self.preparation
            .configuration
            .as_ref()
            .and_then(|entry| entry.command.operands.get(1))
            .map(|option| option & 1)
            .or_else(|| self.native_reset_parameter_ready.then_some(1))
    }

    /// The same reset zeroes Radi+0x320..+0x32B. Field Command16 also clears
    /// the finish halfword; a preview battle request leaves its result unowned.
    pub fn script_condition_finish_word(&self) -> Option<u16> {
        if self.last_request.is_some() {
            return None;
        }
        self.preparation
            .configuration
            .as_ref()
            .map(|_| 0)
            .or_else(|| self.native_reset_parameter_ready.then_some(0))
    }
    pub fn retained_bytes(&self) -> usize {
        fn preparation_bytes(value: &BattlePreparation) -> usize {
            value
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

    pub(crate) fn prepare_battle_transition(&mut self, command: &DecodedCommand) {
        let entry = BattlePreparationCommand {
            command: command.clone(),
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
        };
        match command.opcode {
            0x16 => {
                self.battle_transition.preparation = BattlePreparation {
                    configuration: Some(entry),
                    participants: Vec::new(),
                };
            }
            0x17 => {
                // Native BattleInfo owns 25 records (0x2E99F8).
                if self.battle_transition.preparation.participants.len() < 25 {
                    self.battle_transition.preparation.participants.push(entry);
                }
            }
            _ => return,
        }
        self.executed();
    }

    /// Return false for unrelated game-mode requests. A Preview receipt does
    /// not acquire native flag99. The host must reconstruct the field: merely
    /// continuing the caller cannot retire all locks/fades owned by combat.
    pub(crate) fn apply_battle_transition(
        &mut self,
        origin: RequestOrigin,
        command: &DecodedCommand,
    ) -> bool {
        if command.opcode != 0x0a || !matches!(command.argument & 0x3f, 2 | 6) {
            return false;
        }
        // USA 2C2F18..2C2F64 rejects nonzero Radi+174 bits2..3 and clears
        // config flag0. It never starts or queues combat in Step4.
        if self.map.time_transition.is_some() {
            self.field_transition_flags.push((0, false));
            if let Some(seed) = &mut self.session_seed {
                seed.state.flags.set(0, false);
            }
            self.executed();
            return true;
        }
        // Once the native refusal gate passes, combat must own the field
        // transition before the reaction can be restored or continued.
        let reason = format!(
            "battle transition mode {} by character {}/{} has no combat/return owner",
            command.argument & 0x3f,
            self.slot_defaults.0,
            self.slot_defaults.1
        );
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            self.refuse_accuracy("WG10", reason);
        } else {
            let mut fault = crate::accuracy::UnsupportedBehavior::new("WG10", reason, self.tick);
            fault.script = Some(u32::from(origin.script));
            fault.opcode = Some(command.opcode);
            let _ = self.accuracy_limitation(fault,
                "request host reconstruction of the field from live persistent state; abandon the unsupported interaction without a battle result (Preview fallback, not native combat)");
        }
        if self.accuracy_fault.is_some() {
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
            result: BattleTransitionResult::Unavailable,
        });
        if let Some(previous) = self
            .battle_transition
            .reaction_flag_zero
            .remove(&self.slot_defaults)
        {
            self.field_transition_flags.push((0, previous));
            if let Some(seed) = &mut self.session_seed {
                seed.state.flags.set(0, previous);
            }
        }
        self.note(
            lycoris_core::Severity::Warning,
            "session.battle.transition_unavailable",
            format!("Battle requested by character {}/{} (script mode {} number {}); combat is unavailable. Host field reconstruction is required; no battle result exists.",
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
