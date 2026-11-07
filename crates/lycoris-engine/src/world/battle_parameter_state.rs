//! Distinct ParamStandard/ForShot objects which survive native Deactivate.
use super::*;
use crate::combat::{
    ai::AiAttackSelect,
    character::{LastHit, VoltyGauge},
    effects::EffectRevisions,
};
use std::collections::BTreeSet;

macro_rules! parameter_view {
    ($($field:ident: $kind:ty),* $(,)?) => {
        #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
        struct ParameterView { $($field: $kind),* }
        impl ParameterView {
            fn capture(character: &BattleCharacter) -> Self {
                Self { $($field: character.$field.clone()),* }
            }
            fn restore(&self, character: &mut BattleCharacter) {
                $(character.$field = self.$field.clone();)*
            }
        }
    };
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_parameter_state.rs"]
mod tests;
parameter_view! {
    target: Option<ActorId>, hp: u32, hp_max: u32, hp_writable: bool, damage_stats: DamageStats,
    status_reference: Option<ActorId>, volty: VoltyGauge, volty_reference: Option<ActorId>, ailment: u8,
    ailment_elapsed: f32, revisions: EffectRevisions, active_effects: BTreeSet<u32>,
    additional_hitmark: u8, summon_invincible: bool,
    attack_hit_times: u32, attack_guard_times: u32, damage_times_for_script: u32,
    guard_times_for_script: u32, damage_count_mode: u8, last_attack_damage: u32,
    attack_started_at: f32, attack_serial: u32, damage_serial: u32,
    last_attack: Option<LastHit>, last_damage: Option<LastHit>, last_intersected_point: [f32; 3],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RetainedBattleParameter {
    pub parameters: Option<BattleParameters>,
    view: ParameterView,
    status: u8,
    mode: u32,
    attack_parameter: i32,
    attack_slot: u16,
    attack_keys: [u8; 3],
    shot_motion: u8,
    bypass: [u8; 2],
    untargetable: bool,
    parameter_alias: Option<ActorId>,
    leader_status_owner: Option<ActorId>,
    item_attacks: Option<Vec<RuntimeAttack>>,
    item_target: Option<ActorId>,
    tactics_attack_id: Option<u32>,
    runtime_set_flags: BTreeMap<u8, u8>,
    attack_properties: BTreeMap<u8, crate::combat::action::AttackProperties>,
    combo: [u8; 5],
    compensation_frames: BTreeMap<(u8, u8), u8>,
    selection: Option<AiAttackSelect>,
    revenge: [u8; 13],
    revenge_predecessor: u8,
    ailment: Option<crate::combat::ailments::AilmentControl>,
    tactics_acceptance: Option<(bool, Option<u32>)>,
}
impl RetainedBattleParameter {
    pub(super) fn reflect_combo_group(
        &mut self,
        slot: u16,
        keys: [u8; 3],
        combo: [u8; 5],
        frames: &BTreeMap<(u8, u8), u8>,
    ) {
        if self.attack_slot == slot && self.attack_keys == keys {
            self.combo = combo;
            self.compensation_frames = frames.clone();
        }
    }
    /// Native cached parameters keep both StatusParameter references alive
    /// even while another parameter plugin supplies the actor's virtuals.
    pub(crate) fn status_reference_owners(&self) -> [Option<ActorId>; 2] {
        [self.parameter_alias, self.leader_status_owner]
    }

    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .parameters
                .as_ref()
                .map_or(0, BattleParameters::retained_bytes)
            + self.view.active_effects.len() * 4
            + self.runtime_set_flags.len() * 2
            + self.attack_properties.len()
                * std::mem::size_of::<(u8, crate::combat::action::AttackProperties)>()
            + self.compensation_frames.len() * std::mem::size_of::<((u8, u8), u8)>()
            + self.item_attacks.as_ref().map_or(0, |rows| {
                rows.capacity() * std::mem::size_of::<RuntimeAttack>()
                    + rows
                        .iter()
                        .map(|row| row.add_effects.capacity() * 8)
                        .sum::<usize>()
            })
            + self.selection.as_ref().map_or(0, |select| {
                select.entries.capacity() * std::mem::size_of::<crate::combat::ai::AiAttackChoice>()
                    + select.analyze_effects.capacity()
            })
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.parameters.is_some()));
        if let Some(parameters) = &self.parameters {
            parameters.fold_digest(fold);
        }
        for value in [
            self.mode,
            u32::from(self.status),
            self.attack_parameter as u32,
            u32::from(self.attack_slot),
            u32::from(self.shot_motion),
            u32::from(self.bypass[0]),
            u32::from(self.bypass[1]),
            u32::from(self.untargetable),
            self.view.hp,
            self.view.hp_max,
            u32::from(self.view.hp_writable),
            u32::from(self.view.ailment),
            self.view.ailment_elapsed.to_bits(),
            u32::from(self.view.volty.value),
            self.view.volty.carry.to_bits(),
            u32::from(self.view.damage_count_mode),
            u32::from(self.view.additional_hitmark),
            u32::from(self.view.summon_invincible),
            self.view.attack_hit_times,
            self.view.attack_guard_times,
            self.view.damage_times_for_script,
            self.view.guard_times_for_script,
            self.view.last_attack_damage,
            self.view.attack_started_at.to_bits(),
            self.view.attack_serial,
            self.view.damage_serial,
        ] {
            fold(value);
        }
        let stats = self.view.damage_stats;
        for value in [
            u32::from(stats.level),
            u32::from(stats.attack),
            u32::from(stats.defence),
            u32::from(stats.avoidance),
            u32::from(stats.luck),
            u32::from(stats.dexterous),
            u32::from(stats.equipment_element),
            u32::from(stats.defence_element),
        ] {
            fold(value);
        }
        for actor in [
            self.parameter_alias,
            self.leader_status_owner,
            self.item_target,
            self.view.target,
            self.view.volty_reference,
            self.view.status_reference,
        ] {
            crate::combat::character::fold_actor(actor, fold);
        }
        for key in self.attack_keys {
            fold(u32::from(key));
        }
        self.view.revisions.fold_digest(fold);
        fold(self.view.active_effects.len() as u32);
        for key in &self.view.active_effects {
            fold(*key);
        }
        for hit in [self.view.last_attack, self.view.last_damage] {
            fold(u32::from(hit.is_some()));
            if let Some(hit) = hit {
                crate::combat::character::fold_actor(Some(hit.other), fold);
                crate::combat::character::fold_actor(hit.owner, fold);
                fold(hit.time.to_bits());
                fold(hit.extra as u32);
                fold(hit.damage);
                fold(u32::from(hit.kind));
            }
        }
        for value in self.view.last_intersected_point {
            fold(value.to_bits());
        }
        fold(self.tactics_attack_id.unwrap_or(u32::MAX));
        fold(self.runtime_set_flags.len() as u32);
        for (id, value) in &self.runtime_set_flags {
            fold(u32::from(*id));
            fold(u32::from(*value));
        }
        fold(self.attack_properties.len() as u32);
        for (id, properties) in &self.attack_properties {
            fold(u32::from(*id));
            fold(u32::from(properties.class));
            fold(u32::from(properties.target_filter));
            fold(u32::from(properties.script));
        }
        for id in self.combo {
            fold(u32::from(id));
        }
        fold(self.compensation_frames.len() as u32);
        for ((previous, next), frame) in &self.compensation_frames {
            fold(u32::from(*previous));
            fold(u32::from(*next));
            fold(u32::from(*frame));
        }
        fold(u32::from(self.item_attacks.is_some()));
        if let Some(rows) = &self.item_attacks {
            fold(rows.len() as u32);
            for row in rows {
                row.fold_digest(fold);
            }
        }
        let mut auxiliary = super::super::battle_ai::BattleAiAux::default();
        auxiliary.attack_select = self.selection.clone();
        auxiliary.revenge = self.revenge;
        auxiliary.revenge_predecessor = self.revenge_predecessor;
        auxiliary.fold_digest(fold);
        fold(u32::from(self.ailment.is_some()));
        if let Some(ailment) = &self.ailment {
            ailment.fold_digest(fold);
        }
        fold(u32::from(self.tactics_acceptance.is_some()));
        if let Some((enabled, mask)) = self.tactics_acceptance {
            fold(u32::from(enabled));
            fold(mask.unwrap_or(u32::MAX));
        }
    }
}

impl World {
    pub(super) fn battle_retain_parameter(&mut self, id: ActorId, selected: u16) -> io::Result<()> {
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("retained parameter actor absent"))?;
        let plugin = &self.battle.plugins[&id];
        let mut parameters = self.battle.parameters.get(&id).cloned();
        if selected == 0x401
            && let Some(parameters) = &mut parameters
        {
            // The portable HP view and the native life pointer describe the
            // same status. Retain pending writes before exposing another class.
            parameters.publish(
                None,
                character.hp,
                character.owned_volty.value,
                character.ailment,
            );
        }
        let state = RetainedBattleParameter {
            parameters,
            view: ParameterView::capture(character),
            status: plugin.parameter_status,
            mode: plugin.modes[3],
            attack_parameter: plugin.attack_parameter,
            attack_slot: plugin.attack_slot,
            attack_keys: plugin.attack_keys,
            shot_motion: plugin.shot_attack_motion,
            bypass: plugin.attack_bypass,
            untargetable: selected == 0x401 && character.action.untargetable,
            parameter_alias: plugin.parameter_alias,
            leader_status_owner: plugin.leader_status_owner,
            item_attacks: plugin.item_attacks.clone(),
            item_target: plugin.item_target,
            tactics_attack_id: plugin.tactics_attack_id,
            runtime_set_flags: plugin.runtime_set_flags.clone(),
            attack_properties: plugin.catalog.attacks.clone(),
            combo: if selected == 0x401 {
                character.action.combo
            } else {
                [u8::MAX; 5]
            },
            compensation_frames: if selected == 0x401 {
                plugin.catalog.compensation_frames.clone()
            } else {
                BTreeMap::new()
            },
            selection: plugin.ai_aux.attack_select.clone(),
            revenge: plugin.ai_aux.revenge,
            revenge_predecessor: plugin.ai_aux.revenge_predecessor,
            ailment: if selected == 0x401 {
                self.battle.ailments.get(&id).cloned()
            } else {
                None
            },
            tactics_acceptance: self.battle.progression.tactics_acceptance.get(&id).copied(),
        };
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("retained parameter plugin absent"))?
            .retained_parameters
            .insert(selected, state);
        Ok(())
    }
    pub(super) fn battle_restore_parameter(
        &mut self,
        id: ActorId,
        selected: u16,
    ) -> io::Result<()> {
        let mut state = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("retained parameter plugin absent"))?
            .retained_parameters
            .remove(&selected)
            .ok_or_else(|| absent("cached native parameter object was not retained"))?;
        if let Some(owner) = state.parameter_alias {
            if let Some(mut parameters) = self.battle_status_parameters(owner).cloned() {
                parameters.persistent_person = None;
                state.parameters = Some(parameters);
            }
            if let Some(revisions) = self.battle_status_revisions(owner) {
                state.view.revisions = revisions;
            }
        }
        if let Some(parameters) = &state.parameters {
            // Shared consumers, recovery, or growth can update the retained
            // status while its owning plugin is inactive. Its actual fields
            // remain authoritative over an older portable getter snapshot.
            state.view.hp = if selected == 0x401 {
                parameters.hp()
            } else {
                1
            };
            state.view.hp_max = if selected == 0x401 {
                parameters.hp_max()
            } else {
                1
            };
            state.view.damage_stats = parameters.damage_stats();
        }
        state.view.hp_writable = selected == 0x401;
        state.view.status_reference = if selected == 0x402 {
            state.parameter_alias
        } else {
            None
        };
        let character = self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("restored parameter actor absent"))?;
        state.view.restore(character);
        character.action.untargetable = state.untargetable;
        character.action.combo = state.combo;
        if let Some(parameters) = state.parameters {
            self.battle.parameters.insert(id, parameters);
        } else {
            self.battle.parameters.remove(&id);
        }
        if let Some(ailment) = state.ailment {
            self.battle.ailments.insert(id, ailment);
        } else {
            self.battle.ailments.remove(&id);
        }
        if let Some(acceptance) = state.tactics_acceptance {
            self.battle
                .progression
                .tactics_acceptance
                .insert(id, acceptance);
        } else {
            self.battle.progression.tactics_acceptance.remove(&id);
        }
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("restored parameter plugin absent"))?;
        plugin.parameter_status = state.status;
        plugin.modes[3] = state.mode;
        plugin.attack_parameter = state.attack_parameter;
        plugin.attack_slot = state.attack_slot;
        plugin.attack_keys = state.attack_keys;
        plugin.shot_attack_motion = state.shot_motion;
        plugin.attack_bypass = state.bypass;
        plugin.parameter_alias = state.parameter_alias;
        plugin.leader_status_owner = state.leader_status_owner;
        plugin.item_attacks = state.item_attacks;
        plugin.item_target = state.item_target;
        plugin.tactics_attack_id = state.tactics_attack_id;
        plugin.runtime_set_flags = state.runtime_set_flags;
        plugin.catalog.attacks = state.attack_properties;
        plugin.catalog.compensation_frames = state.compensation_frames;
        plugin.ai_aux.attack_select = state.selection;
        plugin.ai_aux.revenge = state.revenge;
        plugin.ai_aux.revenge_predecessor = state.revenge_predecessor;
        Ok(())
    }
    pub(super) fn battle_clear_parameter_view(&mut self, id: ActorId) -> io::Result<()> {
        let character = self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("parameter view actor absent"))?;
        character.hp = 1;
        character.hp_max = 1;
        character.hp_writable = false;
        character.damage_stats = DamageStats::base_parameter();
        character.status_reference = None;
        character.volty = VoltyGauge::default();
        character.volty_reference = None;
        character.volty_enabled = false;
        character.ailment = 0;
        character.ailment_elapsed = 0.0;
        character.revisions = EffectRevisions::default();
        character.active_effects.clear();
        character.target = None;
        character.additional_hitmark = 0;
        character.summon_invincible = false;
        character.damage_count_mode = 0;
        character.attack_hit_times = 0;
        character.attack_guard_times = 0;
        character.damage_times_for_script = 0;
        character.guard_times_for_script = 0;
        character.last_attack_damage = 0;
        character.attack_started_at = -1.0;
        character.attack_serial = 0;
        character.damage_serial = 0;
        character.last_attack = None;
        character.last_damage = None;
        character.last_intersected_point = [0.0; 3];
        character.current_attack = Some(RuntimeAttack::native_dummy());
        character.action.untargetable = false;
        character.action.combo = [u8::MAX; 5];
        self.battle.ailments.remove(&id);
        self.battle.progression.tactics_acceptance.remove(&id);
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("parameter view plugin absent"))?;
        plugin.parameter_status = 4;
        plugin.modes[3] = 0;
        plugin.parameter_alias = None;
        plugin.leader_status_owner = None;
        plugin.attack_parameter = -1;
        plugin.attack_slot = 0;
        plugin.attack_keys = [0; 3];
        plugin.shot_attack_motion = 0;
        plugin.attack_bypass = [0; 2];
        plugin.item_attacks = None;
        plugin.item_target = None;
        plugin.tactics_attack_id = None;
        plugin.runtime_set_flags.clear();
        plugin.catalog.compensation_frames.clear();
        // Base GetAttackParam returns the global dummy, while motion presence
        // continues to come from the actor's actually loaded animation data.
        plugin.catalog.attacks = plugin
            .catalog
            .motions
            .iter()
            .map(|&motion| (motion, RuntimeAttack::native_dummy().properties()))
            .collect();
        plugin.ai_aux.attack_select = None;
        Ok(())
    }
    /// Canonical own StatusParameter, independent of the active parameter class.
    /// Existing aliases can still read a cached Standard object while its field
    /// character is running Shot or Base parameter virtuals.
    pub(crate) fn battle_status_parameters(&self, owner: ActorId) -> Option<&BattleParameters> {
        if let Some(state) = self
            .battle
            .plugins
            .get(&owner)
            .and_then(|plugin| plugin.retained_parameters.get(&0x401))
        {
            state.parameters.as_ref()
        } else {
            self.battle.parameters.get(&owner).or_else(|| {
                self.battle
                    .progression
                    .retired_status
                    .get(&owner)
                    .map(|status| &status.parameters)
            })
        }
    }
    pub(crate) fn battle_status_parameters_mut(
        &mut self,
        owner: ActorId,
    ) -> Option<&mut BattleParameters> {
        if self
            .battle
            .plugins
            .get(&owner)
            .is_some_and(|plugin| plugin.retained_parameters.contains_key(&0x401))
        {
            self.battle
                .plugins
                .get_mut(&owner)?
                .retained_parameters
                .get_mut(&0x401)?
                .parameters
                .as_mut()
        } else if self.battle.parameters.contains_key(&owner) {
            self.battle.parameters.get_mut(&owner)
        } else {
            self.battle
                .progression
                .retired_status
                .get_mut(&owner)
                .map(|status| &mut status.parameters)
        }
    }
    pub(crate) fn battle_status_revisions(&self, owner: ActorId) -> Option<EffectRevisions> {
        self.battle
            .plugins
            .get(&owner)
            .and_then(|plugin| plugin.retained_parameters.get(&0x401))
            .map(|state| state.view.revisions)
            .or_else(|| {
                self.battle
                    .character(owner)
                    .map(|character| character.revisions)
            })
            .or_else(|| {
                self.battle
                    .progression
                    .retired_status
                    .get(&owner)
                    .map(|status| status.revisions)
            })
    }
    /// Write the captured StatusParameter itself, independently of the
    /// parameter class currently exposing this actor's virtual functions.
    pub(crate) fn battle_set_status_revisions(
        &mut self,
        owner: ActorId,
        revisions: EffectRevisions,
    ) -> io::Result<()> {
        if let Some(state) = self
            .battle
            .plugins
            .get_mut(&owner)
            .and_then(|plugin| plugin.retained_parameters.get_mut(&0x401))
        {
            state.view.revisions = revisions;
        } else if self.battle.parameters.contains_key(&owner)
            && let Some(character) = self.battle.character_mut(owner)
        {
            character.revisions = revisions;
        } else if let Some(status) = self.battle.progression.retired_status.get_mut(&owner) {
            status.revisions = revisions;
        } else {
            return Err(absent("captured status revision owner absent"));
        }
        Ok(())
    }
    /// D6 targets the selected cached object rather than its group's active view.
    pub(crate) fn battle_selected_parameter_damage_count(
        &mut self,
        id: ActorId,
        selected: u16,
        value: u8,
    ) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("parameter message actor absent"))?;
        if plugin.ids[3] == selected {
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("parameter message actor absent"))?
                .damage_count_mode = value;
        } else if let Some(state) = plugin.retained_parameters.get_mut(&selected) {
            state.view.damage_count_mode = value;
        }
        Ok(())
    }
}
