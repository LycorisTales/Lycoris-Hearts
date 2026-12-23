//! The battle damage calculation.
//!
//! The battle owner resolves the attacker's creator chain and supplies that
//! owner's revisions separately from the attacker/shot's parameter getters.
//! Reaction, invincibility, HP writes, and the once-per-swing critical
//! multiplier belong to the action owner, outside this calculation.

use crate::rng::EngineRandom;
use lycoris_core::r5900 as fp;
use std::io;

const ELEMENTAL_TABLE: [[f32; 5]; 5] = [
    [1.0, 1.0, 1.0, 1.0, 1.0],
    [1.0, 0.5, 1.0, 1.0, 1.4],
    [1.0, 1.0, 0.5, 1.4, 1.0],
    [1.0, 1.0, 1.4, 0.5, 1.0],
    [1.0, 1.4, 1.0, 1.0, 0.5],
];

/// Core parameter getter values, after base-plus-bonus clamps to 0..999.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CoreStats {
    pub attack: u16,
    pub defence: u16,
    pub avoidance: u16,
    pub luck: u16,
}

impl CoreStats {
    /// Attack, defence, avoidance and luck status.
    /// Each pair contains the signed base and bonus from the life-data prefix.
    pub fn from_base_bonus(pairs: [[i16; 2]; 4]) -> Self {
        let clamp =
            |[base, bonus]: [i16; 2]| (i32::from(base) + i32::from(bonus)).clamp(0, 999) as u16;
        Self {
            attack: clamp(pairs[0]),
            defence: clamp(pairs[1]),
            avoidance: clamp(pairs[2]),
            luck: clamp(pairs[3]),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EquipmentStats {
    pub weapon_attack: u8,
    pub armour_defence: u8,
}

/// Cached Status2 values, recalculated together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Status2 {
    pub attack: u16,
    pub defence: u16,
    pub queer_resist: u8,
    pub dexterous: u8,
    pub luck: u8,
}

impl Status2 {
    pub fn calculate(core: CoreStats, equipment: EquipmentStats, defence_zero: bool) -> Self {
        let attack = u32::from(core.attack.min(999));
        let defence = u32::from(core.defence.min(999));
        let avoidance = u32::from(core.avoidance.min(999));
        let luck = u32::from(core.luck.min(999));
        let resistance = avoidance / 10 + luck / 20;
        Self {
            attack: (attack + u32::from(equipment.weapon_attack)).min(999) as u16,
            defence: if defence_zero {
                0
            } else {
                (u32::from(equipment.armour_defence) + defence + avoidance / 2 + luck / 5).min(999)
                    as u16
            },
            queer_resist: resistance as u8,
            dexterous: resistance as u8,
            luck: (luck / 8) as u8,
        }
    }
}

/// A snapshot of the actual attacker's or victim's parameter getters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DamageStats {
    pub level: u8,
    pub luck: u16,
    pub avoidance: u16,
    pub attack: u16,
    pub defence: u16,
    pub dexterous: u8,
    pub equipment_element: u8,
    pub defence_element: u8,
}

impl DamageStats {
    /// The base parameter getters' constants. These remain active without a
    /// status parameter object.
    pub const fn base_parameter() -> Self {
        Self {
            level: 1,
            luck: 1,
            avoidance: 1,
            attack: 1,
            defence: 1,
            dexterous: 1,
            equipment_element: 0,
            defence_element: 0,
        }
    }
}

/// Revisions belong to the first creator with order id < 2000, if one exists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DamageOwner {
    /// Order bit 25.
    pub never_miss: bool,
    /// Signed volty-break attack revision.
    pub volty_damage_bonus: i16,
    /// Signed critical revision.
    pub critical_bonus: i16,
}

/// The subset of attack parameter/set fields read by the formula.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DamageAttack {
    pub power: f32,
    pub damage_type: u8,
    pub flags: u8,
    /// Set element: 0..4, or 5 to use the attacker's equipment element.
    pub element: u8,
    /// The set's attack class; every nonzero class skips the physical hit check.
    pub attack_class: u8,
    /// Skips the physical hit check (KH2 hits cannot be evaded).
    pub sure_hit: bool,
}

impl DamageAttack {
    pub fn from_apc(
        set: &lycoris_formats::apc::ApcSet,
        parameter: &lycoris_formats::apc::ApcParameter,
    ) -> Self {
        Self {
            power: parameter.power,
            damage_type: parameter.damage_type,
            flags: parameter.flags,
            element: set.element,
            attack_class: set.attack_class,
            sure_hit: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DamageMode {
    #[default]
    Normal,
    Guarded,
    GuardBroken,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DamageInput {
    pub attacker: DamageStats,
    pub target: DamageStats,
    pub owner: Option<DamageOwner>,
    pub attack: DamageAttack,
    pub mode: DamageMode,
    pub volty: bool,
    pub damage_chain: u32,
    pub guard_chain: u32,
}

/// The calculation's result. A miss is -1, with aux -1 and no critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DamageResult {
    pub damage: i32,
    /// The attacker's `Status2` attack for types 1/5, otherwise -1 (also -1 on miss).
    pub aux: i32,
    pub element: u8,
    pub critical: bool,
}

/// Return the elemental multiplier; invalid table indices are refused.
pub fn elemental_effect(attack: u8, defence: u8) -> io::Result<f32> {
    ELEMENTAL_TABLE
        .get(usize::from(attack))
        .and_then(|row| row.get(usize::from(defence)))
        .copied()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "damage element is outside the 5-by-5 table",
            )
        })
}

fn truncate_damage(value: f32) -> io::Result<i32> {
    // cvt.w.s is only defined for representable finite inputs. Do not replace
    // corrupt source values with Rust's saturating float-to-integer fallback.
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "damage value cannot be represented by the native signed result",
        ));
    }
    Ok(value as i32)
}

/// Calculate the result, consuming only its branch's RNG draws.
///
/// Normal physical/no-defence calculations require nonzero levels because
/// the critical roll uses unsigned Luk/Lv divisions. Known invalid
/// inputs are rejected before drawing; a computed float overflow may be
/// detected after its branch has consumed draws.
pub fn calculate_damage(
    input: &DamageInput,
    random: &mut EngineRandom,
) -> io::Result<DamageResult> {
    let attacker = input.attacker;
    let target = input.target;
    let attack = input.attack;
    let element = if attack.element == 5 {
        attacker.equipment_element
    } else {
        attack.element
    };
    let mut result = DamageResult {
        damage: 0,
        aux: -1,
        element,
        critical: false,
    };
    if matches!(attack.damage_type, 1 | 4 | 5) && !attack.power.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "damage power is not finite",
        ));
    }
    match attack.damage_type {
        4 => {
            result.damage = truncate_damage(attack.power)?;
            return Ok(result);
        }
        3 => {
            if input.mode != DamageMode::Guarded {
                result.damage = i32::from(random.draw() & 0xff < 0x99);
            }
            return Ok(result);
        }
        1 | 5 => {}
        _ => return Ok(result),
    }
    let elemental = elemental_effect(element, target.defence_element)?;
    if input.mode == DamageMode::Normal && (attacker.level == 0 || target.level == 0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "normal damage critical roll has a zero level divisor",
        ));
    }

    if attack.damage_type == 1
        && input.owner.is_some_and(|owner| !owner.never_miss)
        && attack.attack_class == 0
        && attack.flags & 0x80 == 0
        && !attack.sure_hit
    {
        let difference = (i32::from(attacker.luck) + i32::from(attacker.level))
            - (i32::from(target.avoidance) + i32::from(target.level));
        let hit = if difference > 0 {
            100
        } else if difference >= -20 {
            95
        } else if difference >= -50 {
            90
        } else if difference >= -100 {
            85
        } else {
            75
        };
        // The comparison is strict >: a roll equal to hit succeeds.
        if random.draw_modulo(100) > hit {
            result.damage = -1;
            return Ok(result);
        }
    }

    result.aux = i32::from(attacker.attack);
    let mut value = if attack.damage_type == 1 {
        ((2 * u32::from(attacker.attack)) as f32 - f32::from(target.defence)).max(0.0)
            * f32::from_bits(0x3e80_0000)
    } else {
        f32::from(attacker.attack)
    };
    let roll = fp::mul(f32::from_bits(0x3d23_d70a), random.draw_float());
    value = fp::mul(value, fp::add(f32::from_bits(0x3f7a_e148), roll));
    value = fp::add(value, f32::from(attacker.dexterous));
    let chain = fp::mul(
        f32::from_bits(0x3c23_d70a),
        input.damage_chain.min(99) as f32,
    );
    value = fp::mul(value, fp::add(1.0, chain));
    value = fp::mul(value, attack.power);
    value = fp::mul(value, elemental);
    if value <= 2.0 {
        value = (random.draw_modulo(2) + 1) as f32;
    }
    if input.volty
        && let Some(owner) = input.owner
        && owner.volty_damage_bonus != 0
    {
        value = fp::mul(
            value,
            fp::div((i32::from(owner.volty_damage_bonus) + 100) as f32, 100.0),
        );
    }
    result.damage = truncate_damage(value)?;
    match input.mode {
        DamageMode::Normal => {
            let attacker_ratio = u32::from(attacker.luck) / u32::from(attacker.level);
            let target_ratio = u32::from(target.luck) / u32::from(target.level);
            let critical = attacker_ratio as i32 - target_ratio as i32
                + input
                    .owner
                    .map_or(0, |owner| i32::from(owner.critical_bonus))
                + random.draw_modulo(100) as i32;
            result.critical = critical >= 95;
        }
        DamageMode::Guarded => {
            result.damage = match input.guard_chain {
                0 => truncate_damage(fp::add(
                    f32::from_bits(0x3f7d_70a4),
                    fp::mul(f32::from_bits(0x3dcc_cccd), fp::cvt_s_w(result.damage)),
                ))?,
                1 => truncate_damage(fp::add(
                    f32::from_bits(0x3f7d_70a4),
                    fp::mul(f32::from_bits(0x3d4c_cccd), fp::cvt_s_w(result.damage)),
                ))?,
                _ => 0,
            };
        }
        DamageMode::GuardBroken => {
            result.damage = truncate_damage(fp::add(
                f32::from_bits(0x3f7d_70a4),
                fp::mul(f32::from_bits(0x3ecc_cccd), fp::cvt_s_w(result.damage)),
            ))?;
        }
    }
    Ok(result)
}

#[cfg(test)]
#[path = "../../tests/unit/combat/damage.rs"]
mod tests;
