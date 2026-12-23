//! Mod feature `kh2-combo`'s Scan: the enemy HP gauge over Jack's target.
use super::World;
use crate::{
    actors::ActorId,
    combat::{kh2_abilities::Ability, kh2_mp_gauge::Quad, kh2_scan::Gauge},
};
use std::io;

impl World {
    /// What Scan shows for Jack (`id`): his target and its units now and in
    /// all, while he has Scan on and the target is an enemy that can be
    /// beaten (a fighter the fight's order makes invulnerable is not). A
    /// target at 0 HP stays shown until it is let go or removed, so the last
    /// hit drains.
    fn kh2_scan_shown(&self, id: ActorId) -> Option<(ActorId, u32, u32)> {
        let scale = self.kh2_combo.as_ref()?.scan.as_ref()?;
        if self.kh2_abilities().value(Ability::Scan) == 0 {
            return None;
        }
        let me = self.battle.character(id)?;
        let target = self.battle.character(me.target?)?;
        if target.team == me.team
            || target.effect
            || !target.hp_writable
            || target.order.flags.invulnerable()
        {
            return None;
        }
        let (now, whole) = scale.units(target.damage_stats.level, target.hp, target.hp_max);
        Some((target.actor, now, whole))
    }

    /// One Run of Scan's gauge on the HUD, while Jack (`id`) holds a
    /// Keyblade.
    pub(in crate::world) fn kh2_scan_step(&mut self, id: ActorId) -> io::Result<()> {
        if !self.kh2_combo_owner(id) {
            return Ok(());
        }
        let Some(sequence) = self.kh2_magic_data().and_then(|magic| magic.gauge.clone()) else {
            return Ok(());
        };
        let shown = self.kh2_scan_shown(id);
        if let Some(hud) = self.battle.presentation.hud.as_mut() {
            hud.kh2_scan.step(&sequence, shown)?;
        }
        Ok(())
    }

    /// The quads of Scan's gauge a HUD draws, while Jack holds a Keyblade
    /// and leads.
    pub(crate) fn kh2_scan_frame(&self, gauge: &Gauge) -> Option<Vec<Quad>> {
        let leads = |character: &crate::combat::character::BattleCharacter| {
            character.controlled_hero && self.kh2_combo_owner(character.actor)
        };
        if !self.battle.characters.iter().any(leads) {
            return None;
        }
        let sequence = self.kh2_magic_data()?.gauge.clone()?;
        let quads = gauge.frame(&sequence).ok()?;
        (!quads.is_empty()).then_some(quads)
    }
}
