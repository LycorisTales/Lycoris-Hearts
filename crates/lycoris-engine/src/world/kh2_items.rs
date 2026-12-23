//! Mod feature `kh2-combo`'s Ether in battle, the camp and the shops, and
//! Jack's MP coming back with his HP outside battle.
use super::World;
use crate::{
    combat::kh2_ether::{self, Ether, JACK},
    inventory::ItemInfo,
    personal::PersonalData,
};

/// Current HP and max HP of a personal record.
fn life(person: &PersonalData) -> (i32, i32) {
    let bytes = person.prefix();
    let word =
        |at: usize| i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let max = word(4).wrapping_add(word(8)).max(0).min(word(12));
    (word(0), max)
}

impl World {
    /// The Ether, when the mod adds it.
    pub(crate) fn kh2_ether(&self) -> Option<Ether> {
        self.kh2_combo.as_ref()?.ether
    }

    /// Whether an Ether would do anything for Jack now: not while his MP is
    /// full outside MP Charge.
    pub(crate) fn kh2_ether_usable(&self) -> bool {
        self.kh2_magic_data().is_some()
            && kh2_ether::usable(
                self.session_seed
                    .as_ref()
                    .and_then(|seed| seed.state.kh2_mp),
            )
    }

    /// An Ether of `share` (hundredths of a percent) used on person
    /// `target` from the camp: Jack's MP only.
    pub(in crate::world) fn kh2_ether_camp(
        &self,
        state: &mut crate::game_state::PersistentGameState,
        target: u32,
        share: u32,
    ) {
        let Some(magic) = self.kh2_magic_data() else {
            return;
        };
        if target != JACK {
            return;
        }
        if let Some(mp) = state.kh2_mp {
            state.kh2_mp = Some(kh2_ether::apply(mp, share, magic.charge_per_mp));
        }
    }

    /// Jack's current HP and max HP, outside battle.
    pub(in crate::world) fn kh2_jack_life(&self) -> Option<(i32, i32)> {
        self.session_seed.as_ref()?.state.people.get(JACK).map(life)
    }

    /// Jack's HP rose from `before` outside battle, by anything but an item:
    /// his MP comes back by the same share of its max, all of it (MP Charge
    /// ended) when his HP is full.
    pub(in crate::world) fn kh2_mp_follow_hp(&mut self, before: i32) {
        let Some((after, max)) = self.kh2_jack_life() else {
            return;
        };
        if after <= before || max <= 0 {
            return;
        }
        let Some(rate) = self.kh2_magic_data().map(|magic| magic.charge_per_mp) else {
            return;
        };
        let Some(seed) = self.session_seed.as_mut() else {
            return;
        };
        // MP never spent is full already.
        let Some(mut mp) = seed.state.kh2_mp else {
            return;
        };
        if after >= max {
            mp.refill();
        } else {
            let share = i64::from(after - before) * 10000 / i64::from(max);
            mp = kh2_ether::apply(mp, share.clamp(0, 10000) as u32, rate);
        }
        seed.state.kh2_mp = Some(mp);
    }

    /// Jack's HP was made full (a level-up, a fight that starts him at full
    /// HP): his MP is full too.
    pub(in crate::world) fn kh2_mp_refill(&mut self) {
        if self.kh2_magic_data().is_none() {
            return;
        }
        if let Some(seed) = self.session_seed.as_mut()
            && let Some(mut mp) = seed.state.kh2_mp
        {
            mp.refill();
            seed.state.kh2_mp = Some(mp);
        }
    }

    /// Merchant `merchant`'s buy list with the Ether added after its
    /// template, when the merchant sells that; `None` leaves it as it is.
    pub(in crate::world) fn kh2_shop_with_ether(
        &self,
        merchant: &PersonalData,
    ) -> Option<PersonalData> {
        let ether = self.kh2_ether()?;
        let entries: Vec<ItemInfo> = merchant.inventory.entries().copied().collect();
        if entries.iter().any(|entry| entry.item() == ether.item) {
            return None;
        }
        let at = entries
            .iter()
            .position(|entry| entry.item() == ether.template && entry.flags() & 7 == 0)?;
        // As the template is listed: its count and flags, the Ether's item.
        let mut info = entries[at];
        info.0[..2].copy_from_slice(&ether.item.to_le_bytes());
        let mut shop = merchant.clone();
        shop.inventory.insert_after(at, info).ok()?;
        Some(shop)
    }
}
