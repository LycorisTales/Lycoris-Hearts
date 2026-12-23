//! Standard-parameter initialization, equipment, and persistent-person
//! writeback. Effects and the second data attach run after this initialization.

use super::{
    assets::BattleSourceTables,
    damage::{CoreStats, DamageStats, EquipmentStats, Status2},
    setup::BattleOrder,
};
use crate::personal::PersonalData;
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

/// Restoring the pushed parameters restores field PMF entry 9 independently of
/// the life-data alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RestoredEmotion {
    pub value: u8,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleParameters {
    /// The canonical life-data prefix plus the person/enemy tail.
    pub life: Vec<u8>,
    /// Instance byte zero people use live persistent data; all other records
    /// are private copies. The record is never inferred from the character team.
    pub persistent_person: Option<u16>,
    pub is_enemy: bool,
    /// The cached ailment, independent from the life record's ailment byte.
    /// A null first-variant SE finish can clear the shared personal ailment
    /// byte without changing a later instance 0's cached ailment.
    cached_ailment: u8,
    pub equipment: [Option<u16>; 4],
    pub core: CoreStats,
    pub status2: Status2,
    pub equipment_stats: EquipmentStats,
    pub ailment_evasion: [u8; 11],
    pub weapon_reach: f32,
    pub weapon_class: u8,
    pub attack_element: u8,
    pub defence_element: u8,
    /// The pushed parameters precede the challenge opponent's temporary
    /// HP/ailment/Volty.
    fresh_state: Option<(i32, u8, u8, u8)>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn word(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

impl BattleParameters {
    pub fn initialize(
        order: BattleOrder,
        person: Option<&PersonalData>,
        sources: &BattleSourceTables,
    ) -> io::Result<Self> {
        let character = u16::try_from(order.character)
            .map_err(|_| invalid("battle character is outside native parameter addressing"))?;
        let is_enemy = character >= 1000;
        let mut life = if character < 305 {
            let person = person
                .ok_or_else(|| invalid("battle person has no live persistent parameter record"))?;
            let mut life = person.to_bytes().to_vec();
            if person.inventory.has_extra_slots() {
                person.inventory.append_extra_slots(&mut life);
            }
            life
        } else if is_enemy {
            sources
                .enemy(character, order.flags.enemy_variant())?
                .to_vec()
        } else {
            return Err(invalid(
                "standard battle parameter has no native person/enemy record",
            ));
        };
        let cap = word(&life, 0x0c);
        if cap < 0 {
            return Err(invalid("battle HP cap is negative"));
        }
        let maximum = word(&life, 4).wrapping_add(word(&life, 8)).max(0).min(cap);
        let mut hp = word(&life, 0);
        if hp == 0 {
            hp = 1.min(maximum);
            life[..4].copy_from_slice(&hp.to_le_bytes());
        }
        if !is_enemy && life[0x54] == 10 {
            life[0x54] = 0;
        }
        let fresh_state = if !is_enemy && order.flags.fresh_person() {
            // Pushing stores the emotion getter into one byte, even though the
            // field parameter is signed 16-bit; restoring uses lbu.
            let previous = (hp, life[0x24], life[0x54], life[0x7a]);
            life[..4].copy_from_slice(&maximum.to_le_bytes());
            life[0x24] = 50;
            life[0x54] = 0;
            Some(previous)
        } else {
            None
        };
        let items = ItemParameters::parse(&sources.item_parameters, 1024)?;
        let mut result = Self {
            persistent_person: (character < 305 && order.instance as u8 == 0).then_some(character),
            is_enemy,
            cached_ailment: if is_enemy { 0 } else { life[0x54] },
            equipment: [None; 4],
            core: CoreStats::default(),
            status2: Status2::default(),
            equipment_stats: EquipmentStats::default(),
            ailment_evasion: [0; 11],
            weapon_reach: 0.0,
            weapon_class: 0,
            attack_element: 0,
            defence_element: 0,
            fresh_state,
            life,
        };
        result.refresh_equipment(person, &items, false)?;
        Ok(result)
    }

    /// An equipment change re-reads only the equipment: reuse its authored item
    /// decoding without rerunning initialization or replacing life, ailment,
    /// Volty, and the challenge restoration record.
    pub fn refresh_equipment(
        &mut self,
        person: Option<&PersonalData>,
        items: &ItemParameters<'_>,
        defence_zero: bool,
    ) -> io::Result<()> {
        let mut equipment = [None; 4];
        if let Some(person) = person.filter(|_| !self.is_enemy) {
            for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
                let item = items.record(u32::from(entry.item()))?;
                let slot = match item.kind() {
                    1 => 0,
                    2 => 1,
                    3 if equipment[2].is_none() => 2,
                    3 => 3,
                    _ => continue,
                };
                if equipment[slot].is_none() {
                    equipment[slot] = Some(entry.item());
                }
            }
        }
        let equipment_bytes: [Option<[u8; 28]>; 4] = equipment
            .map(|item| {
                item.map(|id| items.record(u32::from(id)).map(|record| *record.bytes()))
                    .transpose()
            })
            .into_iter()
            .collect::<io::Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| invalid("battle equipment slot count changed"))?;
        let weapon = equipment_bytes[0].as_ref();
        let armour = equipment_bytes[1].as_ref();
        let equipment_stats = EquipmentStats {
            weapon_attack: weapon.map_or(0, |row| ((word(row, 0x18) as u32 >> 11) & 255) as u8),
            armour_defence: armour.map_or(0, |row| {
                ((u16::from_le_bytes([row[0x1a], row[0x1b]]) >> 7) & 255) as u8
            }),
        };
        let core = CoreStats::from_base_bonus([0x14, 0x18, 0x1c, 0x20].map(|at| {
            [
                i16::from_le_bytes([self.life[at], self.life[at + 1]]),
                i16::from_le_bytes([self.life[at + 2], self.life[at + 3]]),
            ]
        }));
        let ailment_evasion = std::array::from_fn(|slot| {
            let shift = (slot as u32).wrapping_sub(1).wrapping_mul(2) & 31;
            let percent = |bits: u32| [0, 25, 50, 100][((bits >> shift) & 3) as usize];
            let native = if self.is_enemy {
                percent(word(&self.life, 0x50) as u32)
            } else {
                0
            };
            equipment_bytes[1..]
                .iter()
                .flatten()
                .fold(native, |best, row| {
                    best.max(percent(word(row, 0x18) as u32 & 0x000f_ffff))
                })
        });
        self.equipment = equipment;
        self.core = core;
        self.status2 = Status2::calculate(core, equipment_stats, defence_zero);
        self.equipment_stats = equipment_stats;
        self.ailment_evasion = ailment_evasion;
        self.weapon_reach = weapon.map_or(0.0, |row| {
            [-20.0, 0.0, 20.0, 0.0][usize::from((row[0x1a] >> 3) & 3)]
        });
        self.weapon_class = weapon.map_or(0, |row| {
            ((u16::from_le_bytes([row[0x18], row[0x19]]) >> 7) & 15) as u8
        });
        self.attack_element = weapon.map_or(0, |row| row[0x18] & 7);
        self.defence_element =
            armour.map_or((self.life[0x10] >> 1) & 7, |row| (row[0x1a] >> 4) & 7);
        Ok(())
    }

    pub fn hp(&self) -> u32 {
        word(&self.life, 0).max(0) as u32
    }
    pub fn hp_max(&self) -> u32 {
        word(&self.life, 4)
            .wrapping_add(word(&self.life, 8))
            .max(0)
            .min(word(&self.life, 0x0c)) as u32
    }
    pub fn level(&self) -> u8 {
        self.life[0x25]
    }
    pub fn volty(&self) -> u8 {
        self.life[0x24]
    }
    pub fn ailment(&self) -> u8 {
        self.cached_ailment
    }
    pub fn damage_stats(&self) -> DamageStats {
        DamageStats {
            level: self.level(),
            luck: self.core.luck,
            avoidance: self.core.avoidance,
            attack: self.status2.attack,
            defence: self.status2.defence,
            dexterous: self.status2.dexterous,
            equipment_element: self.attack_element,
            defence_element: self.defence_element,
        }
    }

    /// Writes the cached ailment on every call, and a non-enemy's life-record
    /// ailment byte even when `ailment` already equals the cached value.
    pub fn set_ailment_only(&mut self, person: Option<&mut PersonalData>, ailment: u8) {
        self.cached_ailment = ailment;
        if !self.is_enemy {
            self.life[0x54] = ailment;
            if self.persistent_person.is_some()
                && let Some(person) = person
            {
                person.prefix_mut()[0x54] = ailment;
            }
        }
    }

    /// Commit portable getter changes without deriving the raw life-record
    /// ailment byte from an unchanged cached ailment. Exact direct life-record
    /// writes are mirrored separately.
    /// HP/death/revival mutations update the portable q getter before publication;
    /// explicit setters use set_ailment_only even for the same cached q.
    pub fn publish(&mut self, person: Option<&mut PersonalData>, hp: u32, volty: u8, ailment: u8) {
        if self.cached_ailment != ailment {
            self.set_ailment_only(None, ailment);
        }
        let hp = hp.min(self.hp_max()) as i32;
        self.life[..4].copy_from_slice(&hp.to_le_bytes());
        self.life[0x24] = volty;
        if self.persistent_person.is_some()
            && let Some(person) = person
        {
            person.prefix_mut()[..4].copy_from_slice(&self.life[..4]);
            person.prefix_mut()[0x24] = volty;
            person.prefix_mut()[0x54] = self.life[0x54];
        }
    }

    pub fn finish(&mut self, mut person: Option<&mut PersonalData>) -> Option<RestoredEmotion> {
        if let Some((hp, volty, ailment, emotion)) = self.fresh_state.take() {
            // Restoring the pushed parameters is an explicit restoration,
            // including same-q.
            self.set_ailment_only(person.as_deref_mut(), ailment);
            self.publish(
                person.as_deref_mut(),
                hp.max(0) as u32,
                volty.min(100),
                ailment,
            );
            self.life[0x7a..0x7c].copy_from_slice(&i16::from(emotion).to_le_bytes());
            if let Some(person) = person {
                person.prefix_mut()[0x7a..0x7c].copy_from_slice(&i16::from(emotion).to_le_bytes());
            }
            Some(RestoredEmotion { value: emotion })
        } else {
            None
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.life.capacity()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.persistent_person.map_or(u32::MAX, u32::from));
        fold(u32::from(self.is_enemy));
        fold(u32::from(self.cached_ailment));
        fold(self.life.len() as u32);
        for chunk in self.life.chunks(4) {
            let mut bytes = [0; 4];
            bytes[..chunk.len()].copy_from_slice(chunk);
            fold(u32::from_le_bytes(bytes));
        }
        for item in self.equipment {
            fold(item.map_or(u32::MAX, u32::from));
        }
        for value in [
            self.core.attack,
            self.core.defence,
            self.core.avoidance,
            self.core.luck,
            self.status2.attack,
            self.status2.defence,
        ] {
            fold(u32::from(value));
        }
        for value in [
            self.status2.queer_resist,
            self.status2.dexterous,
            self.status2.luck,
            self.equipment_stats.weapon_attack,
            self.equipment_stats.armour_defence,
        ] {
            fold(u32::from(value));
        }
        fold(self.weapon_reach.to_bits());
        fold(u32::from(self.weapon_class));
        fold(u32::from(self.attack_element));
        fold(u32::from(self.defence_element));
        for value in self.ailment_evasion {
            fold(u32::from(value));
        }
        fold(u32::from(self.fresh_state.is_some()));
        if let Some((hp, volty, ailment, emotion)) = self.fresh_state {
            fold(hp as u32);
            fold(u32::from(volty));
            fold(u32::from(ailment));
            fold(u32::from(emotion));
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/parameters.rs"]
mod tests;
