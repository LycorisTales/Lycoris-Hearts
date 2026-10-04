//! Persistent inventory calls made by the native battle-results lists.
use super::*;
use crate::{
    combat::reward_results::{ResultInventoryRow, replace_inventory_item, result_inventory_rows},
    inventory::ItemInfo,
};
use lycoris_formats::item_parameters::ItemParameters;

impl World {
    /// Instance-zero StatusParameter+60 borrows PersonalData directly, even
    /// when its Standard parameter object is currently cached behind Base/Shot.
    /// Native reflection therefore changes these getters in the same Run.
    pub(crate) fn battle_reflect_personal_growth(&mut self, character: u32) -> io::Result<()> {
        let prefix = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(character))
            .ok_or_else(|| io::Error::other("reflected experience person absent"))?
            .prefix()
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
            let weakness = self
                .battle_status_parameters(*owner)
                .ok_or_else(|| io::Error::other("reflected experience status owner absent"))?
                .ailment()
                == 5
                || self.battle.effects.contains(
                    crate::combat::effects::EffectActor {
                        actor: *owner,
                        character,
                        instance: 0,
                    },
                    0x59,
                    0xfff,
                );
            let parameter = self
                .battle_status_parameters_mut(*owner)
                .ok_or_else(|| io::Error::other("reflected experience status owner absent"))?;
            for (at, length) in [(0, 16), (0x14, 16), (0x25, 1), (0x50, 4)] {
                parameter.life[at..at + length].copy_from_slice(&prefix[at..at + length]);
            }
            super::battle_effects::recalculate_parameter(parameter, weakness);
        }
        let views = self
            .battle
            .characters
            .iter()
            .filter_map(|actor| {
                self.battle
                    .plugins
                    .get(&actor.actor)
                    .filter(|plugin| matches!(plugin.ids[3], 0x401 | 0x402))?;
                let owner = self.battle_own_status_owner(actor.actor).ok()?;
                owners.contains(&owner).then_some((actor.actor, owner))
            })
            .collect::<Vec<_>>();
        for (view, owner) in views {
            let status = self
                .battle_status_parameters(owner)
                .ok_or_else(|| io::Error::other("shared experience status owner absent"))?
                .clone();
            let standard = self.battle.plugins[&view].ids[3] == 0x401;
            let actor = self
                .battle
                .character_mut(view)
                .ok_or_else(|| io::Error::other("results status view actor absent"))?;
            if standard {
                actor.hp = status.hp();
                actor.hp_max = status.hp_max();
            }
            actor.damage_stats = status.damage_stats();
            if view != owner {
                let parameter =
                    self.battle.parameters.get_mut(&view).ok_or_else(|| {
                        io::Error::other("shared experience getter status absent")
                    })?;
                for (at, length) in [(0, 16), (0x14, 16), (0x25, 1), (0x50, 4)] {
                    parameter.life[at..at + length].copy_from_slice(&status.life[at..at + length]);
                }
                parameter.core = status.core;
                parameter.status2 = status.status2;
            }
        }
        Ok(())
    }
    /// CLevelUpWindow::RecoveryStatus USA3FADF0. A living Standard parameter
    /// clears its ailment and restores the HP max shown by this panel. Base and
    /// Shot IsLive virtuals return one and their setters are empty. The dead
    /// configured hero running Standard alone uses
    /// the persistent HP-max fallback. Its aliased HP getters see that write,
    /// while the knockout and action state remain unchanged.
    pub(crate) fn battle_results_recover_character(
        &mut self,
        assets: &mut dyn EventAssets,
        character: u32,
        shown_hp_max: i32,
    ) -> io::Result<()> {
        let Some(actor) = self
            .battle
            .characters
            .iter()
            .find(|actor| actor.order.character == character && actor.order.instance as u8 == 0)
            .map(|actor| actor.actor)
        else {
            // The source panel retains an actual character pointer; a missing
            // pointer has no recovery target (USA3FAE08).
            return Ok(());
        };
        let standard = self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[3] == 0x401);
        if !standard {
            // USA383410 IsLive=1; the following SetQueerState and SetHp
            // virtuals are no-ops for Base400 and Shot402. Their borrowed raw
            // status is not the HP view this panel is allowed to restore.
            return Ok(());
        }
        let live = self
            .battle
            .character(actor)
            .ok_or_else(|| io::Error::other("results recovery actor absent"))?
            .live();
        if live {
            self.battle_clear_ailment(assets, actor, false)?;
            // These cleanup commands need no RNG or script creation. Consume
            // them now: result panels run while character actions are halted.
            let mut index = 0;
            while index < self.battle.progression.pending_effects.len() {
                let command = &self.battle.progression.pending_effects[index];
                let cleanup = matches!(command,
                    crate::combat::effects::EffectCommand::SetAilment { actor: target, ailment: 0, .. }
                    | crate::combat::effects::EffectCommand::BuffFinished { actor: target, .. }
                    if *target == actor);
                if !cleanup {
                    index += 1;
                    continue;
                }
                let command = self.battle.progression.pending_effects.remove(index);
                if matches!(
                    command,
                    crate::combat::effects::EffectCommand::SetAilment { .. }
                ) {
                    self.battle_delete_ailment_control(assets, actor)?;
                } else if !self.battle_effect_presentation(assets, &command)? {
                    return Err(io::Error::other(
                        "result ailment cleanup has no presentation owner",
                    ));
                }
            }
            self.battle
                .character_mut(actor)
                .ok_or_else(|| io::Error::other("results recovery actor absent"))?
                .set_hp(shown_hp_max);
            self.battle_publish_effect_parameters();
            return Ok(());
        }
        let hero = self
            .session_seed
            .as_ref()
            .map(|seed| u32::from(seed.state.config.current_character()))
            .ok_or_else(|| io::Error::other("results recovery personal state absent"))?;
        if character != hero {
            return Ok(());
        }
        self.require_camp_use_write_access(Some(hero), "level-up hero HP recovery")?;
        let person = self
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("results recovery personal state absent"))?
            .state
            .people
            .get_mut(hero)
            .ok_or_else(|| io::Error::other("results recovery hero absent"))?;
        let bytes = person.prefix_mut();
        let value = |at: usize| {
            i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let maximum = value(4).wrapping_add(value(8)).max(0).min(value(12));
        bytes[..4].copy_from_slice(&maximum.to_le_bytes());
        let hp_status: [u8; 16] = std::array::from_fn(|index| bytes[index]);
        // StatusParameter+60 points directly at instance-zero PersonalData.
        // Mirror that external write into cached Standard objects as well as
        // active getter snapshots, so a later publisher cannot undo it.
        let owners = self
            .battle
            .plugins
            .keys()
            .chain(self.battle.progression.retired_status.keys())
            .copied()
            .filter(|owner| {
                self.battle_status_parameters(*owner)
                    .is_some_and(|parameter| parameter.persistent_person == Some(hero as u16))
            })
            .collect::<std::collections::BTreeSet<_>>();
        for owner in &owners {
            self.battle_status_parameters_mut(*owner)
                .ok_or_else(|| io::Error::other("results recovery status owner absent"))?
                .life[..16]
                .copy_from_slice(&hp_status);
        }
        let views = self
            .battle
            .characters
            .iter()
            .filter_map(|actor| {
                self.battle
                    .plugins
                    .get(&actor.actor)
                    .filter(|plugin| matches!(plugin.ids[3], 0x401 | 0x402))?;
                let owner = self.battle_own_status_owner(actor.actor).ok()?;
                owners.contains(&owner).then_some(actor.actor)
            })
            .collect::<Vec<_>>();
        for view in views {
            if self.battle.plugins[&view].ids[3] == 0x401 {
                let actor = self
                    .battle
                    .character_mut(view)
                    .ok_or_else(|| io::Error::other("results status view actor absent"))?;
                actor.hp = maximum as u32;
                actor.hp_max = maximum as u32;
            }
            if let Some(parameter) = self.battle.parameters.get_mut(&view) {
                parameter.life[..16].copy_from_slice(&hp_status);
            }
        }
        Ok(())
    }
    pub(crate) fn battle_results_inventory(&self) -> io::Result<Vec<ResultInventoryRow>> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("results inventory state absent"))?;
        let hero = u32::from(seed.state.config.current_character());
        let person = seed
            .state
            .people
            .get(hero)
            .ok_or_else(|| io::Error::other("results hero inventory absent"))?;
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        result_inventory_rows(&person.inventory, &table)
    }

    /// CMyItemListWindow::SetSelectItem USA3FE2DC writes immediately on a
    /// successful selection. The UI exchanges its two retained rows only after
    /// this method succeeds; closing a screen does not add the leftovers again.
    pub(crate) fn battle_results_swap_inventory(
        &mut self,
        index: u32,
        incoming: ItemInfo,
    ) -> io::Result<Option<ItemInfo>> {
        let hero = self
            .session_seed
            .as_ref()
            .map(|seed| u32::from(seed.state.config.current_character()))
            .ok_or_else(|| io::Error::other("results inventory state absent"))?;
        self.require_camp_use_write_access(Some(hero), "battle results inventory replacement")?;
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let person = self
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("results inventory state absent"))?
            .state
            .people
            .get_mut(hero)
            .ok_or_else(|| io::Error::other("results hero inventory absent"))?;
        replace_inventory_item(&mut person.inventory, &table, index, incoming)
    }
}
