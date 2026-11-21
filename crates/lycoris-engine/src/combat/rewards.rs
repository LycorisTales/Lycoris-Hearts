//! Battle acquisition: collect rewards during battle, settle only result
//! list 1, then wait for the experience reflection.

use super::character::volty_float;
use super::effects::{EffectActor, RewardRevisions};
use super::reward_results::{LevelGrowth, ReflectionRecord};
use crate::camera_runtime::r5900;
use crate::{actors::ActorId, flags::EventFlags, inventory::PersonalInventory, rng::EngineRandom};
use lycoris_formats::item_parameters::ItemParameters;
use std::{io, mem::size_of};

pub const MAX_DROPS: usize = 30;
pub const MAX_MONEY: u32 = 99_999_999;
pub const MAX_EXPERIENCE: u32 = 9_999_999;
const ACQUISITION_CAP: u32 = 0x7fff_ffff;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::ItemInfo;
    fn identity(character: u32) -> EffectActor {
        EffectActor {
            actor: ActorId {
                index: character as u16,
                generation: 1,
            },
            character,
            instance: 0,
        }
    }
    fn empty_inventory() -> PersonalInventory {
        PersonalInventory {
            first: [ItemInfo([0; 4]); 10],
            second: [ItemInfo([0; 4]); 100],
        }
    }
    fn participant(character: u32) -> RewardParticipant {
        RewardParticipant {
            identity: identity(character),
            team: 0,
            native_order: true,
            field_party_member: true,
            live: true,
            ailment: 0,
            used_formation: false,
            personal_skill: None,
        }
    }
    fn table_bytes() -> Vec<u8> {
        let mut bytes = vec![0; 28 * 40];
        bytes[28 + 0x14] = 7 << 4;
        bytes[28 + 0x15] = 8;
        bytes[2 * 28 + 0x14] = 7 << 4;
        bytes[2 * 28 + 0x16] = 16;
        bytes
    }
    #[test]
    fn drops_merge_saturate_and_individual_items_stop_at_thirty() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let mut acquisition = Acquisition::default();
        acquisition.add_dropped_item(1, 200, 45, &table).unwrap();
        acquisition.add_dropped_item(1, 100, 50, &table).unwrap();
        assert_eq!(
            acquisition.drops[0],
            DroppedItem {
                item: 1,
                count: 255,
                flags: 0,
                source: 45
            }
        );
        acquisition.add_dropped_item(2, 40, 45, &table).unwrap();
        assert_eq!(acquisition.drops.len(), MAX_DROPS);
        assert!(acquisition.drops[1..].iter().all(|drop| drop.count == 1));
    }
    #[test]
    fn only_dead_nonplayer_characters_below_2000_add_rewards() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let mut random = EngineRandom::from_seed(2);
        let initial = random.clone();
        let mut acquisition = Acquisition::default();
        let mut dead = DeletedRewardCharacter {
            identity: identity(1000),
            team: 1,
            live: false,
            attached: false,
            money: 20,
            experience: 30,
            normal_item: 1,
            normal_drop_rate: 100,
            status2_luck: 10,
            stolen_item: false,
            drops: vec![DropSlot {
                item: 1,
                count: 3,
                flags: 6,
            }],
        };
        acquisition
            .character_deleted(&dead, &table, &mut random)
            .unwrap();
        assert_eq!((acquisition.money, acquisition.experience), (20, 30));
        assert!(acquisition.drops.is_empty());
        assert_eq!(random, initial);
        dead.team = 0;
        acquisition
            .character_deleted(&dead, &table, &mut random)
            .unwrap();
        dead.team = 1;
        dead.live = true;
        acquisition
            .character_deleted(&dead, &table, &mut random)
            .unwrap();
        dead.live = false;
        dead.identity = identity(2000);
        acquisition
            .character_deleted(&dead, &table, &mut random)
            .unwrap();
        assert_eq!((acquisition.money, acquisition.experience), (20, 30));
    }
    #[test]
    fn must_drop_rows_roll_the_growth_rate_and_enemies_draw_a_count() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let deleted = |character: u32, rate: u8| DeletedRewardCharacter {
            identity: identity(character),
            team: 1,
            live: false,
            attached: true,
            money: 0,
            experience: 0,
            normal_item: 0,
            normal_drop_rate: rate,
            status2_luck: 0,
            stolen_item: false,
            drops: vec![DropSlot {
                item: 1,
                count: 3,
                flags: 6,
            }],
        };
        // An enemy's growth row at rate 0 is never kept, but the roll is drawn.
        let mut random = EngineRandom::from_seed(5);
        let mut expected = random.clone();
        expected.draw_modulo(100);
        let mut acquisition = Acquisition::default();
        acquisition
            .character_deleted(&deleted(1000, 0), &table, &mut random)
            .unwrap();
        assert!(acquisition.drops.is_empty());
        assert_eq!(random, expected);
        // At rate 100 an enemy keeps it, with Random(count) + 1 of the item.
        let mut random = EngineRandom::from_seed(5);
        let mut expected = random.clone();
        expected.draw_modulo(100);
        let count = expected.draw_modulo(3) + 1;
        let mut acquisition = Acquisition::default();
        acquisition
            .character_deleted(&deleted(1000, 100), &table, &mut random)
            .unwrap();
        assert_eq!(
            acquisition.drops,
            [DroppedItem {
                item: 1,
                count: count as u8,
                flags: 0,
                source: 1000
            }]
        );
        assert_eq!(random, expected);
        // A person rolls the same way but keeps the authored count.
        let mut random = EngineRandom::from_seed(5);
        let mut expected = random.clone();
        expected.draw_modulo(100);
        let mut acquisition = Acquisition::default();
        acquisition
            .character_deleted(&deleted(45, 100), &table, &mut random)
            .unwrap();
        assert_eq!(acquisition.drops[0].count, 3);
        assert_eq!(acquisition.drops[0].source, 45);
        assert_eq!(random, expected);
        // A positive item revision doubles the rate: 50 always passes.
        let mut random = EngineRandom::from_seed(5);
        let mut acquisition = Acquisition::default();
        acquisition.revisions.item = 1;
        acquisition
            .character_deleted(&deleted(1000, 50), &table, &mut random)
            .unwrap();
        assert_eq!(acquisition.drops.len(), 1);
    }
    #[test]
    fn losing_results_do_not_settle_inventory_money_or_progress() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        for result in [0x200, 0x300, 0x400, 0] {
            let mut acquisition = Acquisition {
                money: 500,
                experience: 1000,
                ..Acquisition::default()
            };
            let mut random = EngineRandom::from_seed(17);
            let before = random.clone();
            let input = SettlementInput {
                result_word: result,
                hero: 1,
                party_money: 20,
                weapon_skill_points: [0; 4],
                party_inventory: &inventory,
                participants: &[],
                declared_personal_luck: &[],
                flags: &flags,
                item_table: &table,
                hero_thresholds: None,
                force_volty: false,
            };
            let output = acquisition.liquidate(&input, &mut random).unwrap();
            assert!(output.complete);
            assert!(output.updates.is_empty());
            assert_eq!(random, before);
        }
    }
    #[test]
    fn a_full_stack_keeps_unobtained_rows_and_sorts_them_after_obtained_items() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let mut inventory = empty_inventory();
        inventory.second[0] = ItemInfo([1, 0, 99, 0]);
        let mut acquisition = Acquisition::default();
        acquisition.add_dropped_item(1, 5, 0, &table).unwrap();
        acquisition.add_dropped_item(2, 1, 0, &table).unwrap();
        let input = SettlementInput {
            result_word: 0x100,
            hero: 1,
            party_money: 0,
            weapon_skill_points: [0; 4],
            party_inventory: &inventory,
            participants: &[],
            declared_personal_luck: &[],
            flags: &flags,
            item_table: &table,
            hero_thresholds: None,
            force_volty: false,
        };
        let output = acquisition
            .liquidate(&input, &mut EngineRandom::from_seed(1))
            .unwrap();
        assert!(!output.complete);
        assert_eq!(acquisition.drops[0].item, 2);
        assert_eq!(acquisition.drops[1].flags, 3);
        assert_eq!(acquisition.obtained_drop_count, 1);
    }
    #[test]
    fn without_an_overflow_the_drops_keep_the_first_sort_order() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        let mut acquisition = Acquisition::default();
        // Item 2 is individual, so the two drops stay separate rows with
        // equal keys.
        acquisition.add_dropped_item(2, 1, 45, &table).unwrap();
        acquisition.add_dropped_item(2, 1, 50, &table).unwrap();
        let input = SettlementInput {
            result_word: 0x100,
            hero: 1,
            party_money: 0,
            weapon_skill_points: [0; 4],
            party_inventory: &inventory,
            participants: &[],
            declared_personal_luck: &[],
            flags: &flags,
            item_table: &table,
            hero_thresholds: None,
            force_volty: false,
        };
        acquisition
            .liquidate(&input, &mut EngineRandom::from_seed(1))
            .unwrap();
        // Only an overflow sorts the list again, so the single sort's
        // exchange of the equal rows stands.
        let sources: Vec<_> = acquisition.drops.iter().map(|row| row.source).collect();
        assert_eq!(sources, [50, 45]);
        assert_eq!(acquisition.obtained_drop_count, 2);
    }
    #[test]
    fn equal_drop_keys_exchange_the_complete_row() {
        let first = DroppedItem {
            item: 2,
            count: 1,
            flags: 0,
            source: 45,
        };
        let second = DroppedItem {
            item: 2,
            count: 3,
            flags: 0,
            source: 50,
        };
        let mut acquisition = Acquisition {
            drops: vec![first, second],
            ..Acquisition::default()
        };

        acquisition.sort_drops();

        // The sort stops only for a strictly smaller id.
        // Equal keys still exchange count and source along with the item.
        assert_eq!(acquisition.drops, [second, first]);
    }
    #[test]
    fn forced_volty_uses_initial_weapon_while_kill_points_use_current_weapon() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        let thresholds = [[u16::MAX; 11]; 4];
        let mut acquisition = Acquisition::default();
        acquisition.init_by_character(Some(1));
        acquisition.add_skill_point_check(identity(1), 1, Some(3), [0; 4]);
        let input = SettlementInput {
            result_word: 0x100,
            hero: 1,
            party_money: 0,
            weapon_skill_points: [0; 4],
            party_inventory: &inventory,
            participants: &[],
            declared_personal_luck: &[],
            flags: &flags,
            item_table: &table,
            hero_thresholds: Some(&thresholds),
            force_volty: true,
        };
        let output = acquisition
            .liquidate(&input, &mut EngineRandom::from_seed(1))
            .unwrap();
        assert_eq!(acquisition.weapon_skill_points, [0, 0, 1, 0]);
        assert_eq!(acquisition.learned_volty, [1]);
        assert!(output.updates.contains(&RewardUpdate::Flag {
            index: 0x20b,
            value: true
        }));
        assert!(!output.updates.contains(&RewardUpdate::Flag {
            index: 0x20d,
            value: true
        }));
    }
    #[test]
    fn full_experience_filters_recipients_and_stage2_rebuilds_them() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        let mut participants = (1..=7).map(participant).collect::<Vec<_>>();
        participants[0].live = false;
        participants[0].identity.instance = 0x100; // the hero check reads the low byte
        participants[2].live = false;
        participants[3].native_order = false;
        participants[4].field_party_member = false;
        participants[5].team = 1;
        participants[6].identity.character = 2000;
        let input = SettlementInput {
            result_word: 0x102,
            hero: 1,
            party_money: 0,
            weapon_skill_points: [0; 4],
            party_inventory: &inventory,
            participants: &participants,
            declared_personal_luck: &[],
            flags: &flags,
            item_table: &table,
            hero_thresholds: None,
            force_volty: false,
        };
        let mut acquisition = Acquisition {
            experience: 125,
            ..Default::default()
        };
        let output = acquisition
            .liquidate(&input, &mut EngineRandom::from_seed(3))
            .unwrap();
        let granted = output
            .updates
            .iter()
            .filter_map(|update| match update {
                RewardUpdate::Experience {
                    character,
                    delta,
                    no_window,
                } => Some((*character, *delta, *no_window)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(granted, [(1, 125, false), (2, 125, false)]);
        assert_eq!(
            acquisition.pending_experience(),
            [participants[0].identity, identity(2)]
        );
        // The dead hero's physical actor was removed before stage2. A newly
        // attached recipient can be present even without a retained EXP result.
        acquisition
            .select_reflection_recipients(&[identity(2), identity(8)])
            .unwrap();
        assert!(!acquisition.finish_reflection(true).unwrap().complete);
        acquisition.reflect_person(identity(2), 1, None).unwrap();
        acquisition.reflect_person(identity(8), 1, None).unwrap();
        assert!(acquisition.finish_reflection(false).unwrap().complete);
    }
    #[test]
    fn formation_counts_preserve_the_cap_and_reveal_each_row_once() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        let mut participants = (1..=4).map(participant).collect::<Vec<_>>();
        for (index, row, count) in [(0, 5, 14), (1, 5, 14), (2, 5, 250), (3, 40, 14)] {
            participants[index].used_formation = true;
            participants[index].personal_skill = Some(PersonalSkillProgress {
                row,
                level: 1,
                battles: 0,
                formation_battles: count,
            });
        }
        let input = SettlementInput {
            result_word: 0x100,
            hero: 1,
            party_money: 0,
            weapon_skill_points: [0; 4],
            party_inventory: &inventory,
            participants: &participants,
            declared_personal_luck: &[],
            flags: &flags,
            item_table: &table,
            hero_thresholds: None,
            force_volty: false,
        };
        let mut acquisition = Acquisition::default();
        let output = acquisition
            .liquidate(&input, &mut EngineRandom::from_seed(4))
            .unwrap();
        let counts = output
            .updates
            .iter()
            .filter_map(|update| match update {
                RewardUpdate::PersonalSkill {
                    character,
                    progress,
                } => Some((*character, progress.formation_battles)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(counts, [(2, 15), (3, 250), (4, 15)]);
        assert_eq!(acquisition.revealed_skills, [5, 40]);
        assert!(output.updates.contains(&RewardUpdate::Flag {
            index: 0x714,
            value: true
        }));
        assert!(!output.updates.iter().any(|update| matches!(update,
            RewardUpdate::Flag { index, .. } if *index >= 0x77d && *index < 0x780)));
    }
    #[test]
    fn hero_skill_counter_is_published_every_battle_and_level_before_refresh() {
        let mut acquisition = Acquisition {
            stage: AcquisitionStage::AwaitExperience,
            ..Default::default()
        };
        let mut hero = identity(1);
        hero.instance = 0x100;
        let mut progress = PersonalSkillProgress {
            row: 3,
            level: 2,
            battles: 7,
            formation_battles: 0,
        };
        acquisition.select_reflection_recipients(&[hero]).unwrap();
        let first = acquisition.reflect_person(hero, 1, Some(progress)).unwrap();
        let mut flags = EventFlags::from_words([0; 256]);
        for update in &first.updates {
            if let RewardUpdate::Flag { index, value } = *update {
                flags.set(index, value);
            }
            if let RewardUpdate::PersonalSkill { progress: next, .. } = *update {
                progress = next;
            }
        }
        assert_eq!(progress.battles, 8);
        assert_eq!(flag_value(&flags, 0xfb0, 8), 8);
        assert!(acquisition.skill_level_ups.is_empty());
        acquisition.select_reflection_recipients(&[hero]).unwrap();
        let second = acquisition.reflect_person(hero, 1, Some(progress)).unwrap();
        for update in &second.updates {
            if let RewardUpdate::Flag { index, value } = *update {
                flags.set(index, value);
            }
        }
        assert_eq!(flag_value(&flags, 0xfb0, 8), 0);
        assert_eq!(flag_value(&flags, 0x70e, 3), 3);
        assert_eq!(
            acquisition.skill_level_ups,
            [SkillLevelUp {
                character: 1,
                row: 3,
                level: 3
            }]
        );
        let published = second
            .updates
            .iter()
            .position(|update| matches!(update, RewardUpdate::PersonalSkill { .. }))
            .unwrap();
        let refreshed = second
            .updates
            .iter()
            .position(|update| matches!(update, RewardUpdate::RefreshSkill { .. }))
            .unwrap();
        assert!(published < refreshed);
        progress.level = 5;
        progress.battles = 255;
        acquisition.select_reflection_recipients(&[hero]).unwrap();
        let wrapped = acquisition.reflect_person(hero, 1, Some(progress)).unwrap();
        assert!(wrapped.updates.iter().any(|update| matches!(update,
            RewardUpdate::PersonalSkill { progress, .. } if progress.battles == 0 && progress.level == 5)));
    }
    #[test]
    fn special_person_drop_uses_declared_luck_even_without_live_recipients() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        let mut states = Vec::new();
        for (luck, obtained) in [(0, false), (999, true)] {
            let input = SettlementInput {
                result_word: 0x100,
                hero: 1,
                party_money: 0,
                weapon_skill_points: [0; 4],
                party_inventory: &inventory,
                participants: &[],
                declared_personal_luck: &[luck],
                flags: &flags,
                item_table: &table,
                hero_thresholds: None,
                force_volty: false,
            };
            let mut acquisition = Acquisition {
                special_drop: Some((1, 0)),
                ..Default::default()
            };
            let mut random = EngineRandom::from_seed(2); // actual draws: 13, 60
            acquisition.liquidate(&input, &mut random).unwrap();
            assert_eq!(!acquisition.drops.is_empty(), obtained);
            states.push(random);
        }
        assert_eq!(states[0], states[1]); // both paths consume precisely two rolls
    }
    #[test]
    fn unsigned_conversion_pays_zero_below_zero_and_caps_all_64_bits() {
        // The unsigned conversion returns 0 for any negative product.
        for bonus in [-101, -2_000_000_000, i32::MIN] {
            assert_eq!(adjusted_reward(125, bonus, MAX_EXPERIENCE), 0);
        }
        assert_eq!(adjusted_reward(0, -2_000_000_000, MAX_EXPERIENCE), 0);
        // 2^24 * 256.0 = 2^32: SLTU sees all 64 bits, not the zero low word.
        assert_eq!(
            adjusted_reward(16_777_216, 25_500, MAX_EXPERIENCE),
            MAX_EXPERIENCE
        );
        // MUL.S chops 100 * 1.01f just below 101; __pack_f chops 2^24 + 3.
        assert_eq!(adjusted_reward(100, 1, MAX_EXPERIENCE), 100);
        assert_eq!(adjusted_reward(16_777_219, 0, MAX_MONEY), 16_777_218);
    }
    #[test]
    fn large_negative_experience_revision_settles_zero_experience() {
        let bytes = table_bytes();
        let table = ItemParameters::parse(&bytes, 40).unwrap();
        let flags = EventFlags::from_words([0; 256]);
        let inventory = empty_inventory();
        let participants = [participant(1)];
        let input = SettlementInput {
            result_word: 0x100,
            hero: 1,
            party_money: 20,
            weapon_skill_points: [0; 4],
            party_inventory: &inventory,
            participants: &participants,
            declared_personal_luck: &[],
            flags: &flags,
            item_table: &table,
            hero_thresholds: None,
            force_volty: false,
        };
        let mut acquisition = Acquisition {
            money: 40,
            experience: 125,
            revisions: RewardRevisions {
                experience: -2_000_000_000,
                ..RewardRevisions::default()
            },
            ..Acquisition::default()
        };
        let output = acquisition
            .liquidate(&input, &mut EngineRandom::from_seed(5))
            .unwrap();
        assert!(output.updates.contains(&RewardUpdate::Experience {
            character: 1,
            delta: 0,
            no_window: false
        }));
        assert!(output.updates.contains(&RewardUpdate::Money {
            character: 1,
            value: 60
        }));
        assert_eq!((acquisition.money, acquisition.experience), (40, 0));
        assert_eq!(acquisition.stage, AcquisitionStage::AwaitExperience);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AcquisitionStage {
    Collecting,
    AwaitExperience,
    Complete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DropSlot {
    pub item: u16,
    pub count: u8,
    pub flags: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DroppedItem {
    pub item: u16,
    pub count: u8,
    /// bit0: not obtained, bit1: stack full at 99.
    pub flags: u8,
    pub source: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeletedRewardCharacter {
    pub identity: EffectActor,
    pub team: u8,
    pub live: bool,
    pub attached: bool,
    pub money: u32,
    pub experience: u32,
    pub normal_item: u16,
    pub normal_drop_rate: u8,
    pub status2_luck: u8,
    pub stolen_item: bool,
    pub drops: Vec<DropSlot>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PersonalSkillProgress {
    pub row: u8,
    pub level: u8,
    pub battles: u8,
    pub formation_battles: u8,
}

impl PersonalSkillProgress {
    pub fn from_person(person: &crate::personal::PersonalData) -> Self {
        let prefix = person.prefix();
        Self {
            row: prefix[0x58],
            level: prefix[0x59],
            battles: prefix[0x5a],
            formation_battles: prefix[0x5b],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RewardParticipant {
    pub identity: EffectActor,
    pub team: u8,
    pub native_order: bool,
    pub field_party_member: bool,
    pub live: bool,
    pub ailment: u8,
    pub used_formation: bool,
    pub personal_skill: Option<PersonalSkillProgress>,
}

impl RewardParticipant {
    /// The experience search is rebuilt from the current character pool.
    pub fn eligible_for_experience(&self, hero: u32) -> bool {
        self.team == 0
            && self.native_order
            && self.field_party_member
            && self.identity.character < 2000
            && (self.live || (self.identity.character == hero && self.identity.instance as u8 == 0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkillLevelUp {
    pub character: u32,
    pub row: u8,
    pub level: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RewardUpdate {
    Inventory {
        character: u32,
        inventory: Box<PersonalInventory>,
    },
    Money {
        character: u32,
        value: u32,
    },
    WeaponSkillPoints {
        weapon_type: u8,
        value: u32,
    },
    Experience {
        character: u32,
        delta: u32,
        no_window: bool,
    },
    PersonalSkill {
        character: u32,
        progress: PersonalSkillProgress,
    },
    Flag {
        index: u32,
        value: bool,
    },
    Emotion {
        actor: ActorId,
        delta: i8,
    },
    /// Settlement strips all must-drop-eligible rows from each NPC
    /// whose source id appears in the reward list, including overflow rows.
    RemoveDroppableNpcItems {
        character: u32,
    },
    /// Reapply the new innate SE while preserving current HP.
    RefreshSkill {
        actor: ActorId,
        row: u8,
        level: u8,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SettlementOutput {
    pub updates: Vec<RewardUpdate>,
    pub complete: bool,
}

pub struct SettlementInput<'a> {
    pub result_word: u32,
    pub hero: u32,
    pub party_money: u32,
    pub weapon_skill_points: [u32; 4],
    pub party_inventory: &'a PersonalInventory,
    pub participants: &'a [RewardParticipant],
    /// Personal Luck comes from the declared team-zero order list, including
    /// orders with no surviving character.
    pub declared_personal_luck: &'a [u16],
    pub flags: &'a EventFlags,
    pub item_table: &'a ItemParameters<'a>,
    /// Missing HTD0 is a supported branch: counters still settle.
    pub hero_thresholds: Option<&'a [[u16; 11]; 4]>,
    /// A setup bit that forces the initial weapon's Volty unlock after a win.
    pub force_volty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Acquisition {
    pub stage: AcquisitionStage,
    /// The equipped weapon class cached at setup (0xFF when absent).
    pub initial_weapon_type: u8,
    pub money: u32,
    pub experience: u32,
    pub weapon_skill_points: [u32; 4],
    pub revisions: RewardRevisions,
    pub drops: Vec<DroppedItem>,
    pub obtained_drop_count: usize,
    pub learned_attacks: Vec<u8>,
    pub learned_volty: Vec<u8>,
    pub revealed_skills: Vec<u8>,
    pub skill_level_ups: Vec<SkillLevelUp>,
    /// Experience-reflection parameter copies retained for the result-window
    /// countdown.
    pub experience_records: Vec<ReflectionRecord>,
    pub learned_link: u8,
    /// Last attached defeated person, reset even by a later attached enemy.
    pub special_drop: Option<(u16, u8)>,
    pending_experience: Vec<EffectActor>,
}

impl Default for Acquisition {
    fn default() -> Self {
        Self {
            stage: AcquisitionStage::Collecting,
            initial_weapon_type: 0xff,
            money: 0,
            experience: 0,
            weapon_skill_points: [0; 4],
            revisions: RewardRevisions::default(),
            drops: Vec::new(),
            obtained_drop_count: 0,
            learned_attacks: Vec::new(),
            learned_volty: Vec::new(),
            revealed_skills: Vec::new(),
            skill_level_ups: Vec::new(),
            experience_records: Vec::new(),
            learned_link: 0,
            special_drop: None,
            pending_experience: Vec::new(),
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn cap_add(left: u32, right: u32) -> u32 {
    (u64::from(left) + u64::from(right)).min(u64::from(ACQUISITION_CAP)) as u32
}

fn flag_value(flags: &EventFlags, first: u32, count: u32) -> u32 {
    (0..count).fold(0, |value, bit| {
        value | (u32::from(flags.get(first + bit)) << bit)
    })
}

fn write_flag_value(updates: &mut Vec<RewardUpdate>, first: u32, count: u32, value: u32) {
    for bit in 0..count {
        updates.push(RewardUpdate::Flag {
            index: first + bit,
            value: value & (1 << bit) != 0,
        });
    }
}

pub fn must_drop(item: u16, table: &ItemParameters<'_>) -> io::Result<bool> {
    let record = table.record(u32::from(item))?;
    let bytes = record.bytes();
    Ok(((bytes[0x15] >> 3) & 7 == 1 && record.kind() != 6) || record.kind() == 5)
}

pub fn remove_droppable_npc_items(
    inventory: &mut PersonalInventory,
    table: &ItemParameters<'_>,
) -> io::Result<()> {
    let mut index = 0;
    while let Some(row) = inventory.get(index).copied() {
        if must_drop(row.item(), table)? {
            inventory.delete_possession_item(index);
        } else {
            index += 1;
        }
    }
    Ok(())
}

/// The unsigned-to-float conversion passes every nonzero word through an
/// exact double, then narrows it by shifting the guard bits out without
/// rounding: chopped.
fn native_ulltof(amount: u32) -> f32 {
    let nearest = amount as f32;
    if f64::from(nearest) > f64::from(amount) {
        f32::from_bits(nearest.to_bits() - 1)
    } else {
        nearest
    }
}

/// Money and EXP bonus: ADDIU wraps the bonus, and CVT.S.W and DIV.S by 100
/// precede the MUL.S.
fn adjusted_reward(amount: u32, bonus: i32, cap: u32) -> u32 {
    let multiplier = volty_float(bonus.wrapping_add(100)) / 100.0;
    let value = r5900::mul(native_ulltof(amount), multiplier);
    // The float-to-unsigned conversion returns zero when the operand is
    // negative, so a huge negative experience-bonus total pays 0 EXP. Otherwise
    // it builds trunc(value) from two words (0 for NaN, 0xFFFFFFFF from 2^32
    // up): the host's saturating cast.
    let native = value as u64;
    // SLTU tests all 64 bits of v0 against cap + 1; the
    // following SW stores the low word of the capped result.
    native.min(u64::from(cap)) as u32
}

impl Acquisition {
    pub fn init_by_character(&mut self, weapon_type: Option<u8>) {
        self.initial_weapon_type = weapon_type.unwrap_or(0xff);
        self.stage = AcquisitionStage::Collecting;
    }
    pub fn pending_experience(&self) -> &[EffectActor] {
        &self.pending_experience
    }
    pub fn add_revision(&mut self, delta: RewardRevisions) {
        self.revisions.money = self.revisions.money.wrapping_add(delta.money);
        self.revisions.item = self.revisions.item.wrapping_add(delta.item);
        self.revisions.experience = self.revisions.experience.wrapping_add(delta.experience);
    }

    /// Adds a dropped item. Capacity and 255 quantity saturation are deliberate.
    pub fn add_dropped_item(
        &mut self,
        item: u16,
        count: i32,
        source: u16,
        table: &ItemParameters<'_>,
    ) -> io::Result<()> {
        if count == 0 {
            return Ok(());
        }
        if count < 0 {
            return Err(invalid("battle drop count is negative"));
        }
        let individual = table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0;
        if individual {
            let added = (count as usize).min(MAX_DROPS.saturating_sub(self.drops.len()));
            self.drops.extend((0..added).map(|_| DroppedItem {
                item,
                count: 1,
                flags: 0,
                source,
            }));
        } else if let Some(existing) = self.drops.iter_mut().find(|entry| entry.item == item) {
            existing.count = (u32::from(existing.count) + count as u32).min(255) as u8;
        } else if self.drops.len() < MAX_DROPS {
            self.drops.push(DroppedItem {
                item,
                count: count.min(255) as u8,
                flags: 0,
                source,
            });
        }
        Ok(())
    }

    pub fn character_deleted(
        &mut self,
        deleted: &DeletedRewardCharacter,
        table: &ItemParameters<'_>,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if self.stage != AcquisitionStage::Collecting
            || deleted.identity.character >= 2000
            || deleted.team == 0
            || deleted.live
        {
            return Ok(());
        }
        // Validate source records before any counter or RNG mutation.
        for slot in &deleted.drops {
            if slot.flags & 6 != 0 {
                table.record(u32::from(slot.item))?;
            }
        }
        self.money = cap_add(self.money, deleted.money);
        self.experience = cap_add(self.experience, deleted.experience);
        if !deleted.attached {
            return Ok(());
        }
        self.special_drop =
            if deleted.identity.character < 305 && !deleted.stolen_item && deleted.normal_item != 0
            {
                Some((deleted.normal_item, deleted.status2_luck))
            } else {
                None
            };
        if deleted.identity.character < 305
            && self
                .drops
                .iter()
                .any(|entry| u32::from(entry.source) == deleted.identity.character)
        {
            return Ok(());
        }
        for slot in &deleted.drops {
            if slot.flags & 6 == 0 {
                continue;
            }
            if must_drop(slot.item, table)? {
                // Growth items roll against the same doubled rate as normal
                // drops, with no person or stolen gate. A kept row from an
                // enemy (id >= 0x131) holds Random(count) + 1 of the item; a
                // person's keeps the authored count.
                let rate = u32::from(deleted.normal_drop_rate)
                    * if self.revisions.item > 0 { 2 } else { 1 };
                if random.draw_modulo(100) < rate {
                    let count = if deleted.identity.character >= 305 {
                        random.draw_modulo(u32::from(slot.count)) + 1
                    } else {
                        u32::from(slot.count)
                    };
                    self.add_dropped_item(
                        slot.item,
                        count as i32,
                        deleted.identity.character as u16,
                        table,
                    )?;
                }
            } else if deleted.identity.character >= 305 && !deleted.stolen_item {
                // A person (id < 0x131) or a stolen-from dropper returns
                // before any draw. Otherwise the u8 drop rate doubles while
                // the item revision is positive, and one Random(100) drops the
                // row when unsigned-below it. Each kept row is visited in
                // storage order.
                let rate = u32::from(deleted.normal_drop_rate)
                    * if self.revisions.item > 0 { 2 } else { 1 };
                if random.draw_modulo(100) < rate {
                    self.add_dropped_item(slot.item, 1, 0, table)?;
                }
            }
        }
        Ok(())
    }

    pub fn add_skill_point_check(
        &mut self,
        killer: EffectActor,
        hero: u32,
        weapon_type: Option<u8>,
        bonus: [u8; 4],
    ) {
        if self.stage != AcquisitionStage::Collecting
            || killer.character != hero
            || killer.instance as u8 != 0
        {
            return;
        }
        if let Some(weapon_type @ 1..=4) = weapon_type {
            let index = usize::from(weapon_type - 1);
            self.weapon_skill_points[index] =
                cap_add(self.weapon_skill_points[index], 1 + u32::from(bonus[index]));
        }
    }

    /// Shell sort with gaps n/2, n/4, ..., 1. Equal keys exchange the
    /// complete row too, keeping the original count/source ordering.
    pub fn sort_drops(&mut self) {
        let key = |item: &DroppedItem| (item.flags & 2, item.flags & 1, item.item);
        let mut gap = self.drops.len() / 2;
        while gap != 0 {
            for i in gap..self.drops.len() {
                let mut j = i;
                while j >= gap && key(&self.drops[j - gap]) >= key(&self.drops[j]) {
                    self.drops.swap(j - gap, j);
                    j -= gap;
                }
            }
            gap /= 2;
        }
    }

    /// The first liquidation stage. Call once, apply every typed update, then poll the
    /// experience owner and pass each completed recipient to reflect_person.
    pub fn liquidate(
        &mut self,
        input: &SettlementInput<'_>,
        random: &mut EngineRandom,
    ) -> io::Result<SettlementOutput> {
        if self.stage == AcquisitionStage::Complete {
            return Ok(SettlementOutput {
                updates: Vec::new(),
                complete: true,
            });
        }
        if self.stage == AcquisitionStage::AwaitExperience {
            return Ok(SettlementOutput::default());
        }
        if (input.result_word >> 8) & 0x7f != 1 {
            self.stage = AcquisitionStage::Complete;
            return Ok(SettlementOutput {
                updates: Vec::new(),
                complete: true,
            });
        }
        let money = adjusted_reward(self.money, self.revisions.money, MAX_MONEY);
        let experience =
            adjusted_reward(self.experience, self.revisions.experience, MAX_EXPERIENCE);
        let mut staged = self.clone();
        let mut staged_random = random.clone();
        let mut output = SettlementOutput::default();
        for t in 1..=4u8 {
            let index = usize::from(t - 1);
            let old = input.weapon_skill_points[index];
            let new = cap_add(old, staged.weapon_skill_points[index]);
            if let Some(thresholds) = input.hero_thresholds {
                for (j, &threshold) in thresholds[index][..10].iter().enumerate() {
                    let threshold = u32::from(threshold);
                    if new >= threshold && old < threshold {
                        staged.learned_attacks.push(t | ((j as u8) << 4));
                    }
                }
                if new >= u32::from(thresholds[index][10]) && !input.flags.get(0x20a + u32::from(t))
                {
                    output.updates.push(RewardUpdate::Flag {
                        index: 0x20a + u32::from(t),
                        value: true,
                    });
                    staged.learned_volty.push(t);
                }
            }
            output.updates.push(RewardUpdate::WeaponSkillPoints {
                weapon_type: t,
                value: new,
            });
        }
        // The flags are queried after ordinary threshold grants,
        // then appends the cached class once when the setup forces this unlock.
        let class = staged.initial_weapon_type;
        if input.force_volty && class != 0xff {
            let valid_class = (1..=4).contains(&class);
            let known = valid_class
                && (input.flags.get(0x20a + u32::from(class))
                    || staged.learned_volty.contains(&class));
            if !known {
                staged.learned_volty.push(class);
                if valid_class {
                    output.updates.push(RewardUpdate::Flag {
                        index: 0x20a + u32::from(class),
                        value: true,
                    });
                }
            }
        }
        if let Some((item, luck)) = staged.special_drop {
            let personal_luck = input.declared_personal_luck;
            if personal_luck.is_empty() {
                return Err(invalid(
                    "special-person drop requires party personal luck owners",
                ));
            }
            let average = personal_luck.iter().map(|v| u32::from(*v)).sum::<u32>()
                / personal_luck.len() as u32;
            let a = (average / 8) as u8;
            let factor = staged.revisions.item.wrapping_add(100) as f32 / 100.0;
            let rolled = f32::from(a) + factor * staged_random.draw_modulo(100) as f32;
            if !rolled.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&rolled) {
                return Err(invalid("special-person drop conversion is unrepresentable"));
            }
            if rolled as i32 >= 2 * i32::from(luck) + staged_random.draw_modulo(250) as i32 {
                staged.add_dropped_item(item, 1, 0, input.item_table)?;
            }
        }
        staged.sort_drops();
        let mut inventory = input.party_inventory.clone();
        let initial_count = staged.drops.len();
        // Set by a row that did not fit: a whole row, or a part whose
        // remainder row was appended.
        let mut overflowed = false;
        for index in 0..initial_count {
            let row = staged.drops[index];
            let remaining = inventory.set_possession_item(
                input.item_table,
                u32::from(row.item),
                i32::from(row.count),
            )?;
            if remaining >= 0 {
                continue;
            }
            let leftover = remaining.unsigned_abs();
            if leftover == u32::from(row.count) {
                overflowed = true;
                staged.drops[index].flags |= 1;
                let individual =
                    input.item_table.record(u32::from(row.item))?.bytes()[0x16] & 0x10 != 0;
                if !individual
                    && inventory.one_item_num(input.item_table, u32::from(row.item))? == 99
                {
                    staged.drops[index].flags |= 2;
                }
            } else {
                staged.drops[index].count = u32::from(row.count).saturating_sub(leftover) as u8;
                if staged.drops.len() < MAX_DROPS {
                    overflowed = true;
                    staged.drops.push(DroppedItem {
                        item: row.item,
                        count: leftover.min(255) as u8,
                        flags: 3,
                        source: 0,
                    });
                }
            }
        }
        // Only an overflow sorts again and recounts; otherwise every row is
        // obtained and the first sort's order stands (the sort exchanges
        // equal keys, so a second pass would reorder equal rows).
        staged.obtained_drop_count = initial_count;
        if overflowed {
            staged.sort_drops();
            staged.obtained_drop_count = staged
                .drops
                .iter()
                .take_while(|entry| entry.flags & 1 == 0)
                .count();
        }
        output.updates.push(RewardUpdate::Inventory {
            character: input.hero,
            inventory: Box::new(inventory),
        });
        let mut sources = Vec::new();
        for row in &staged.drops {
            if row.source != 0 && row.source < 305 && !sources.contains(&row.source) {
                sources.push(row.source);
                output.updates.push(RewardUpdate::RemoveDroppableNpcItems {
                    character: u32::from(row.source),
                });
            }
        }
        staged.money = money;
        staged.experience = experience;
        output.updates.push(RewardUpdate::Money {
            character: input.hero,
            value: (input.party_money.wrapping_add(money) as i32).clamp(0, MAX_MONEY as i32) as u32,
        });
        for participant in input
            .participants
            .iter()
            .filter(|p| p.eligible_for_experience(input.hero))
        {
            let character = participant.identity.character;
            output.updates.push(RewardUpdate::Experience {
                character,
                delta: experience,
                no_window: false,
            });
            staged.pending_experience.push(participant.identity);
            if let Some(mut progress) = participant.personal_skill
                && !(character == input.hero && participant.identity.instance as u8 == 0)
                && participant.used_formation
            {
                if progress.formation_battles < 100 {
                    progress.formation_battles += 1;
                }
                output.updates.push(RewardUpdate::PersonalSkill {
                    character,
                    progress,
                });
                if progress.formation_battles >= 15 && progress.row != 0 {
                    let known = progress.row < 40
                        && flag_value(input.flags, 0x708 + 3 * u32::from(progress.row - 1), 3) != 0;
                    if !known && !staged.revealed_skills.contains(&progress.row) {
                        staged.revealed_skills.push(progress.row);
                        if progress.row < 40 {
                            write_flag_value(
                                &mut output.updates,
                                0x708 + 3 * u32::from(progress.row - 1),
                                3,
                                1,
                            );
                        }
                    }
                }
            }
            if participant.ailment == 0 {
                output.updates.push(RewardUpdate::Emotion {
                    actor: participant.identity.actor,
                    delta: 1,
                });
            }
        }
        if input
            .participants
            .iter()
            .any(|p| p.identity.character == input.hero && p.identity.instance as u8 == 0)
            && flag_value(input.flags, 0x1bb, 2) == 0
        {
            let mut counter = flag_value(input.flags, 0x62e, 8) + 1;
            if counter >= 15 {
                counter = 0;
                for slot in 0..10 {
                    let id = flag_value(input.flags, 0x6d6 + slot * 4, 4);
                    if id != 0 && (id >= 15 || !input.flags.get(0x6a3 + id)) {
                        if id < 15 {
                            output.updates.push(RewardUpdate::Flag {
                                index: 0x6a3 + id,
                                value: true,
                            });
                        }
                        staged.learned_link = id as u8;
                        break;
                    }
                }
            }
            write_flag_value(&mut output.updates, 0x62e, 8, counter);
        }
        staged.stage = AcquisitionStage::AwaitExperience;
        *self = staged;
        *random = staged_random;
        Ok(output)
    }

    /// The second stage consumes one actual reflection result. The progress
    /// snapshot must be read after applying the first stage's formation count update.
    pub fn reflect_person(
        &mut self,
        identity: EffectActor,
        hero: u32,
        progress: Option<PersonalSkillProgress>,
    ) -> io::Result<SettlementOutput> {
        if self.stage != AcquisitionStage::AwaitExperience {
            return Err(invalid("skill reflection is outside liquidation stage2"));
        }
        let Some(index) = self
            .pending_experience
            .iter()
            .position(|pending| pending.character == identity.character)
        else {
            return Err(invalid(
                "experience reflection has no pending reward recipient",
            ));
        };
        let mut output = SettlementOutput::default();
        if identity.character < 305
            && let Some(mut progress) = progress
            && progress.row != 0
        {
            let mut battles = progress.battles.wrapping_add(1);
            let mut refresh = false;
            if progress.level < 5 && battles >= 2 * progress.level + 5 {
                progress.level = progress.level.saturating_add(1).min(5);
                battles = 0;
                self.skill_level_ups.push(SkillLevelUp {
                    character: identity.character,
                    row: progress.row,
                    level: progress.level,
                });
                if identity.character == hero && identity.instance as u8 == 0 && progress.row < 40 {
                    write_flag_value(
                        &mut output.updates,
                        0x708 + 3 * u32::from(progress.row - 1),
                        3,
                        u32::from(progress.level),
                    );
                }
                refresh = true;
            }
            progress.battles = battles.min(160);
            output.updates.push(RewardUpdate::PersonalSkill {
                character: identity.character,
                progress,
            });
            if refresh {
                output.updates.push(RewardUpdate::RefreshSkill {
                    actor: identity.actor,
                    row: progress.row,
                    level: progress.level,
                });
            }
            // The hero's counter is published on every
            // reflection, independently of whether the skill level rose.
            if identity.character == hero && identity.instance as u8 == 0 && progress.row < 40 {
                write_flag_value(
                    &mut output.updates,
                    0xfa0 + 8 * u32::from(progress.row - 1),
                    8,
                    u32::from(progress.battles),
                );
            }
        }
        self.pending_experience.remove(index);
        Ok(output)
    }

    /// The second liquidation stage rebuilds its search rather than retaining the
    /// first stage's roster: a deleted party actor is no longer a results recipient.
    pub fn select_reflection_recipients(&mut self, recipients: &[EffectActor]) -> io::Result<()> {
        if self.stage != AcquisitionStage::AwaitExperience {
            return Err(invalid("reflection recipient selection is outside stage2"));
        }
        self.pending_experience.clear();
        self.pending_experience.extend_from_slice(recipients);
        Ok(())
    }

    /// Stage 2 polls whether the reflection is waiting, then drains its
    /// parameters. Completion is externally acknowledged so an exp request
    /// cannot be mistaken for a completed level-up just because one frame
    /// elapsed.
    pub fn finish_reflection(&mut self, waiting: bool) -> io::Result<SettlementOutput> {
        if self.stage == AcquisitionStage::Complete {
            return Ok(SettlementOutput {
                updates: Vec::new(),
                complete: true,
            });
        }
        if self.stage != AcquisitionStage::AwaitExperience {
            return Err(invalid("experience wait is outside liquidation stage2"));
        }
        if waiting {
            return Ok(SettlementOutput::default());
        }
        if !self.pending_experience.is_empty() {
            return Err(invalid(
                "experience owner finished with unconsumed result recipients",
            ));
        }
        self.stage = AcquisitionStage::Complete;
        Ok(SettlementOutput {
            updates: Vec::new(),
            complete: true,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        self.drops.capacity() * size_of::<DroppedItem>()
            + self.learned_attacks.capacity()
            + self.learned_volty.capacity()
            + self.revealed_skills.capacity()
            + self.skill_level_ups.capacity() * size_of::<SkillLevelUp>()
            + self.experience_records.capacity() * size_of::<ReflectionRecord>()
            + self
                .experience_records
                .iter()
                .map(|record| record.levels.capacity() * size_of::<LevelGrowth>())
                .sum::<usize>()
            + self.pending_experience.capacity() * size_of::<EffectActor>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.stage as u32);
        fold(u32::from(self.initial_weapon_type));
        fold(self.money);
        fold(self.experience);
        for value in self.weapon_skill_points {
            fold(value);
        }
        fold(self.revisions.money as u32);
        fold(self.revisions.item as u32);
        fold(self.revisions.experience as u32);
        fold(self.drops.len() as u32);
        fold(self.obtained_drop_count as u32);
        for drop in &self.drops {
            fold(u32::from(drop.item));
            fold(u32::from(drop.count));
            fold(u32::from(drop.flags));
            fold(u32::from(drop.source));
        }
        for list in [
            &self.learned_attacks,
            &self.learned_volty,
            &self.revealed_skills,
        ] {
            fold(list.len() as u32);
            for value in list {
                fold(u32::from(*value));
            }
        }
        fold(self.skill_level_ups.len() as u32);
        for skill in &self.skill_level_ups {
            fold(skill.character);
            fold(u32::from(skill.row));
            fold(u32::from(skill.level));
        }
        fold(self.experience_records.len() as u32);
        for record in &self.experience_records {
            record.fold_digest(fold);
        }
        fold(u32::from(self.learned_link));
        fold(u32::from(self.special_drop.is_some()));
        if let Some((item, luck)) = self.special_drop {
            fold(u32::from(item));
            fold(u32::from(luck));
        }
        fold(self.pending_experience.len() as u32);
        for actor in &self.pending_experience {
            fold(u32::from(actor.actor.index));
            fold(actor.actor.generation);
            fold(actor.character);
            fold(actor.instance);
        }
    }
}
