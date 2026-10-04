use super::{AiAttackChoice, AiAttackSelect};
use lycoris_formats::apc::ApcGroup;
use std::io;

impl AiAttackSelect {
    /// USA CBtlAttackSelectInfo::InitParameter 0x386770 and One::InitParameter
    /// 0x3862D0. The combo is the resolved runtime chain, including hero flags.
    pub fn from_apc(group: &ApcGroup, combo: [u8; 5], current_hero: bool) -> io::Result<Self> {
        let mut result = Self::default();
        let mut sets: Vec<_> = group.sets().iter().collect();
        sets.sort_by_key(|set| set.id);
        if sets.is_empty() {
            return Ok(result);
        }
        let mut index = 0;
        while index < sets.len() {
            let set = sets[index];
            index += 1;
            let id = u8::try_from(set.id).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "AI attack-select motion exceeds native byte",
                )
            })?;
            let Some(parameter) = set.parameter(0) else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "native AI attack-select dereferences missing APC parameter zero",
                ));
            };
            for parameter in set.parameters() {
                result.analyze_effects.extend(
                    parameter
                        .active_effects()
                        .map(|effect| (effect.id & 0xfff) as u8),
                );
            }
            if matches!(set.attack_class, 2 | 8 | 9) || !(id == 14 || (25..35).contains(&id)) {
                continue;
            }
            if id != 14 {
                // Native checks the first parameter only, then skips the next
                // slot before applying the combo-followup exclusion.
                if parameter
                    .active_effects()
                    .any(|effect| effect.id & 0xfff == 0x53)
                {
                    index += 1;
                }
                let attack = id % 50 - 25;
                if combo[1..]
                    .iter()
                    .take_while(|attack| **attack != 0xff)
                    .any(|step| *step == attack)
                {
                    continue;
                }
            }
            // One::InitParameter 0x3863F0 returns -1 for unknown classes;
            // the caller deletes that record and continues its source scan.
            let category = match set.attack_class {
                0 => 0,
                1 => 1,
                3 => 2,
                4 | 5 | 10 => 3,
                6 => 4,
                7 => 5,
                _ => continue,
            };
            let attack = if matches!(set.attack_class, 6 | 7) {
                -3
            } else if id == 14 {
                -2
            } else {
                i16::from(id % 50) - 25
            };
            let mut cure_mask = 0;
            if matches!(category, 2 | 5) {
                for effect in parameter.active_effects() {
                    match (effect.id & 0xfff) as u8 {
                        10..=18 => cure_mask |= 1u16 << ((effect.id & 0xfff) as u8 - 9),
                        0x13 => cure_mask |= 0x3fe,
                        0x16 | 0x17 => cure_mask |= 1,
                        _ => (),
                    }
                }
            }
            result.entries.push(AiAttackChoice {
                id: attack,
                category,
                level: id,
                cure_mask,
            });
            result.counts[usize::from(category)] =
                result.counts[usize::from(category)].wrapping_add(1);
            if category == 4 {
                result.can_volty = 1;
            }
            for forbid in 0..2 {
                if forbid != 0 && attack == -3 {
                    continue;
                }
                if cure_mask & 1 != 0 {
                    result.heal_hp[forbid] = 1;
                    if set.target_filter != 1 {
                        result.heal_others[forbid] = 1;
                    }
                }
                let mask = (cure_mask >> 1) & 0x3ff;
                result.cure_self[forbid] |= mask;
                if set.target_filter != 1 {
                    result.cure_others[forbid] |= mask;
                }
            }
        }
        let physical = result.counts[0] != 0;
        let magic = result.counts[1] != 0 || result.counts[4] != 0;
        result.composition = match (physical, magic) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (false, false) => 3,
        };
        if current_hero {
            result.heal_others = [1; 2];
            result.cure_others = [0x1ff; 2];
        }
        Ok(result)
    }

    /// USA GetAnalyzeSpecialEffectExist 0x3864F0. `pairs` is the prepared
    /// resident list at 0x3F3260; the weapon word retains its high-nibble class.
    pub fn analyze_special_effect_mask(
        &self,
        pairs: &[[u8; 2]; 14],
        weapon_effect: Option<u16>,
        decoy_effective: bool,
    ) -> u16 {
        let mut mask = 0u16;
        for (index, pair) in pairs.iter().enumerate() {
            if self
                .analyze_effects
                .iter()
                .any(|effect| pair.contains(effect))
                || weapon_effect.is_some_and(|effect| {
                    effect >> 12 == 5 && pair.iter().any(|id| u16::from(*id) == effect & 0xfff)
                })
            {
                mask |= 1u16 << index;
            }
        }
        if decoy_effective {
            mask |= 0x1000;
        }
        mask
    }
}
