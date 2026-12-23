//! Mod feature `kh2-combo`: Jack's KH2 abilities, chosen on the camp's
//! Abilities screen and kept with the save. Growth abilities have levels;
//! Combo Plus, Air Combo Plus, Lucky Lucky, MP Hastera and Finishing Plus
//! stack; each costs AP from the capacity Jack has earned
//! ([`super::kh2_progress`]).
use std::io;

/// The Abilities screen's pages, in the order L1/R1 steps through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Group {
    Action,
    Growth,
    Support,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Action, Group::Growth, Group::Support];

    /// The mod table's key for the page's name.
    pub fn key(self) -> &'static str {
        match self {
            Group::Action => "action",
            Group::Growth => "growth",
            Group::Support => "support",
        }
    }
}

/// One ability, listed by page and then in the order the screen shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Ability {
    Guard,
    UpperSlash,
    Slapshot,
    DodgeSlash,
    SlideDash,
    GuardBreak,
    Explosion,
    FinishingLeap,
    Counterguard,
    AerialSweep,
    AerialSpiral,
    HorizontalSlash,
    AerialFinish,
    RetaliatingSlash,
    FlashStep,
    AerialDive,
    MagnetBurst,
    VicinityBreak,
    TrinityLimit,
    HighJump,
    AerialDodge,
    Glide,
    DodgeRoll,
    ComboPlus,
    AirComboPlus,
    ComboBoost,
    AirComboBoost,
    FinishingPlus,
    NegativeCombo,
    ComboMaster,
    QuickRun,
    AerialRecovery,
    BerserkCharge,
    ExperienceBoost,
    LeafBracer,
    MagicLockOn,
    Jackpot,
    LuckyLucky,
    FireBoost,
    BlizzardBoost,
    ThunderBoost,
    ItemBoost,
    MpRage,
    MpHaste,
    MpHastera,
    MpHastega,
    Defender,
    DamageControl,
    SecondChance,
    OnceMore,
    NoExperience,
    CombinationBoost,
    Scan,
}

/// Places in the saved values; an ability keeps its place whatever the
/// screen order.
const SLOTS: usize = 64;

impl Ability {
    /// Every ability, by page (action, growth, support) and within a page
    /// in KH2's order: its ability item number (`kh2_items`), as KH2's own
    /// Abilities screen lists them (Guard first in action, Scan first in
    /// support).
    pub const ALL: [Ability; 53] = [
        Ability::Guard,
        Ability::UpperSlash,
        Ability::TrinityLimit,
        Ability::Slapshot,
        Ability::DodgeSlash,
        Ability::SlideDash,
        Ability::GuardBreak,
        Ability::Explosion,
        Ability::FinishingLeap,
        Ability::Counterguard,
        Ability::AerialSweep,
        Ability::AerialSpiral,
        Ability::HorizontalSlash,
        Ability::AerialFinish,
        Ability::RetaliatingSlash,
        Ability::FlashStep,
        Ability::AerialDive,
        Ability::MagnetBurst,
        Ability::VicinityBreak,
        Ability::HighJump,
        Ability::QuickRun,
        Ability::AerialDodge,
        Ability::Glide,
        Ability::DodgeRoll,
        Ability::Scan,
        Ability::AerialRecovery,
        Ability::ComboPlus,
        Ability::AirComboPlus,
        Ability::ComboBoost,
        Ability::AirComboBoost,
        Ability::FinishingPlus,
        Ability::NegativeCombo,
        Ability::BerserkCharge,
        Ability::CombinationBoost,
        Ability::ExperienceBoost,
        Ability::LeafBracer,
        Ability::MagicLockOn,
        Ability::NoExperience,
        Ability::Jackpot,
        Ability::LuckyLucky,
        Ability::FireBoost,
        Ability::BlizzardBoost,
        Ability::ThunderBoost,
        Ability::ItemBoost,
        Ability::MpRage,
        Ability::MpHaste,
        Ability::Defender,
        Ability::SecondChance,
        Ability::OnceMore,
        Ability::MpHastera,
        Ability::MpHastega,
        Ability::ComboMaster,
        Ability::DamageControl,
    ];

    /// The ability's place in the saved values.
    fn slot(self) -> usize {
        match self {
            Ability::HighJump => 0,
            Ability::DodgeRoll => 1,
            Ability::AerialDodge => 2,
            Ability::Glide => 3,
            Ability::Guard => 4,
            Ability::ComboPlus => 5,
            Ability::AirComboPlus => 6,
            Ability::NegativeCombo => 7,
            Ability::FinishingPlus => 8,
            Ability::ComboMaster => 9,
            Ability::UpperSlash => 10,
            Ability::Slapshot => 11,
            Ability::DodgeSlash => 12,
            Ability::SlideDash => 13,
            Ability::GuardBreak => 14,
            Ability::Explosion => 15,
            Ability::FinishingLeap => 16,
            Ability::Counterguard => 17,
            Ability::AerialSweep => 18,
            Ability::AerialSpiral => 19,
            Ability::HorizontalSlash => 20,
            Ability::AerialFinish => 21,
            Ability::FlashStep => 22,
            Ability::AerialDive => 23,
            Ability::MagnetBurst => 24,
            Ability::VicinityBreak => 25,
            Ability::ComboBoost => 26,
            Ability::AirComboBoost => 27,
            Ability::RetaliatingSlash => 28,
            Ability::QuickRun => 29,
            Ability::AerialRecovery => 30,
            Ability::BerserkCharge => 31,
            Ability::ExperienceBoost => 32,
            Ability::LeafBracer => 33,
            Ability::MagicLockOn => 34,
            Ability::Jackpot => 35,
            Ability::LuckyLucky => 36,
            Ability::FireBoost => 37,
            Ability::BlizzardBoost => 38,
            Ability::ThunderBoost => 39,
            Ability::ItemBoost => 40,
            Ability::MpRage => 41,
            Ability::MpHaste => 42,
            Ability::MpHastera => 43,
            Ability::MpHastega => 44,
            Ability::Defender => 45,
            Ability::DamageControl => 46,
            Ability::SecondChance => 47,
            Ability::OnceMore => 48,
            Ability::NoExperience => 49,
            Ability::TrinityLimit => 50,
            Ability::CombinationBoost => 51,
            Ability::Scan => 52,
        }
    }

    /// KH2's ability item ids for this ability: one per level for a growth
    /// ability (as the packer's text table has them).
    pub fn kh2_items(self) -> &'static [u16] {
        match self {
            Ability::HighJump => &[94, 95, 96, 97],
            Ability::DodgeRoll => &[564, 565, 566, 567],
            Ability::AerialDodge => &[102, 103, 104, 105],
            Ability::Glide => &[106, 107, 108, 109],
            Ability::Guard => &[82],
            Ability::ComboPlus => &[162],
            Ability::AirComboPlus => &[163],
            Ability::NegativeCombo => &[394],
            Ability::FinishingPlus => &[393],
            Ability::ComboMaster => &[539],
            Ability::UpperSlash => &[137],
            Ability::Slapshot => &[262],
            Ability::DodgeSlash => &[263],
            Ability::SlideDash => &[264],
            Ability::GuardBreak => &[265],
            Ability::Explosion => &[266],
            Ability::FinishingLeap => &[267],
            Ability::Counterguard => &[268],
            Ability::AerialSweep => &[269],
            Ability::AerialSpiral => &[270],
            Ability::HorizontalSlash => &[271],
            Ability::AerialFinish => &[272],
            Ability::FlashStep => &[559],
            Ability::AerialDive => &[560],
            Ability::MagnetBurst => &[561],
            Ability::VicinityBreak => &[562],
            Ability::ComboBoost => &[390],
            Ability::AirComboBoost => &[391],
            Ability::RetaliatingSlash => &[273],
            Ability::QuickRun => &[98, 99, 100, 101],
            Ability::AerialRecovery => &[158],
            Ability::BerserkCharge => &[395],
            Ability::ExperienceBoost => &[401],
            Ability::LeafBracer => &[402],
            Ability::MagicLockOn => &[403],
            Ability::Jackpot => &[406],
            Ability::LuckyLucky => &[407],
            Ability::FireBoost => &[408],
            Ability::BlizzardBoost => &[409],
            Ability::ThunderBoost => &[410],
            Ability::ItemBoost => &[411],
            Ability::MpRage => &[412],
            Ability::MpHaste => &[413],
            Ability::MpHastera => &[421],
            Ability::MpHastega => &[422],
            Ability::Defender => &[414],
            Ability::DamageControl => &[542],
            Ability::SecondChance => &[415],
            Ability::OnceMore => &[416],
            Ability::NoExperience => &[404],
            Ability::TrinityLimit => &[198],
            Ability::CombinationBoost => &[400],
            Ability::Scan => &[138],
        }
    }

    /// The ability and level (1 for an ability without levels) KH2's ability
    /// item `item` names.
    pub fn of_kh2_item(item: u16) -> Option<(Ability, u8)> {
        Ability::ALL.iter().find_map(|ability| {
            ability
                .kh2_items()
                .iter()
                .position(|id| *id == item)
                .map(|at| (*ability, at as u8 + 1))
        })
    }

    /// The ability an attack-table row asks for, by the row's ability bit.
    pub fn from_bit(bit: u16) -> Option<Ability> {
        Some(match bit {
            18 => Ability::UpperSlash,
            90 => Ability::Slapshot,
            91 => Ability::DodgeSlash,
            92 => Ability::SlideDash,
            93 => Ability::GuardBreak,
            94 => Ability::Explosion,
            95 => Ability::FinishingLeap,
            96 => Ability::Counterguard,
            97 => Ability::AerialSweep,
            98 => Ability::AerialSpiral,
            99 => Ability::HorizontalSlash,
            100 => Ability::AerialFinish,
            101 => Ability::RetaliatingSlash,
            177 => Ability::FlashStep,
            178 => Ability::AerialDive,
            179 => Ability::MagnetBurst,
            180 => Ability::VicinityBreak,
            _ => return None,
        })
    }

    pub fn group(self) -> Group {
        match self {
            Ability::HighJump
            | Ability::QuickRun
            | Ability::AerialDodge
            | Ability::Glide
            | Ability::DodgeRoll => Group::Growth,
            Ability::Guard
            | Ability::UpperSlash
            | Ability::Slapshot
            | Ability::DodgeSlash
            | Ability::SlideDash
            | Ability::GuardBreak
            | Ability::Explosion
            | Ability::FinishingLeap
            | Ability::Counterguard
            | Ability::AerialSweep
            | Ability::AerialSpiral
            | Ability::HorizontalSlash
            | Ability::AerialFinish
            | Ability::RetaliatingSlash
            | Ability::FlashStep
            | Ability::AerialDive
            | Ability::MagnetBurst
            | Ability::VicinityBreak
            | Ability::TrinityLimit => Group::Action,
            _ => Group::Support,
        }
    }

    /// The mod table's key prefix for this ability's text.
    pub fn key(self) -> &'static str {
        match self {
            Ability::HighJump => "high_jump",
            Ability::DodgeRoll => "dodge_roll",
            Ability::AerialDodge => "aerial_dodge",
            Ability::Glide => "glide",
            Ability::Guard => "guard",
            Ability::ComboPlus => "combo_plus",
            Ability::AirComboPlus => "air_combo_plus",
            Ability::FinishingPlus => "finishing_plus",
            Ability::NegativeCombo => "negative_combo",
            Ability::ComboMaster => "combo_master",
            Ability::UpperSlash => "upper_slash",
            Ability::Slapshot => "slapshot",
            Ability::DodgeSlash => "dodge_slash",
            Ability::SlideDash => "slide_dash",
            Ability::GuardBreak => "guard_break",
            Ability::Explosion => "explosion",
            Ability::FinishingLeap => "finishing_leap",
            Ability::Counterguard => "counterguard",
            Ability::AerialSweep => "aerial_sweep",
            Ability::AerialSpiral => "aerial_spiral",
            Ability::HorizontalSlash => "horizontal_slash",
            Ability::AerialFinish => "aerial_finish",
            Ability::FlashStep => "flash_step",
            Ability::AerialDive => "aerial_dive",
            Ability::MagnetBurst => "magnet_burst",
            Ability::VicinityBreak => "vicinity_break",
            Ability::ComboBoost => "combo_boost",
            Ability::AirComboBoost => "air_combo_boost",
            Ability::RetaliatingSlash => "retaliating_slash",
            Ability::QuickRun => "quick_run",
            Ability::AerialRecovery => "aerial_recovery",
            Ability::BerserkCharge => "berserk_charge",
            Ability::ExperienceBoost => "experience_boost",
            Ability::LeafBracer => "leaf_bracer",
            Ability::MagicLockOn => "magic_lock_on",
            Ability::Jackpot => "jackpot",
            Ability::LuckyLucky => "lucky_lucky",
            Ability::FireBoost => "fire_boost",
            Ability::BlizzardBoost => "blizzard_boost",
            Ability::ThunderBoost => "thunder_boost",
            Ability::ItemBoost => "item_boost",
            Ability::MpRage => "mp_rage",
            Ability::MpHaste => "mp_haste",
            Ability::MpHastera => "mp_hastera",
            Ability::MpHastega => "mp_hastega",
            Ability::Defender => "defender",
            Ability::DamageControl => "damage_control",
            Ability::SecondChance => "second_chance",
            Ability::OnceMore => "once_more",
            Ability::NoExperience => "no_experience",
            Ability::TrinityLimit => "trinity_limit",
            Ability::CombinationBoost => "combination_boost",
            Ability::Scan => "scan",
        }
    }

    /// Growth abilities have levels LV1, LV2, LV3 and MAX (1..=4).
    pub fn growth(self) -> bool {
        self.group() == Group::Growth
    }

    /// Whether copies stack (a count instead of on).
    pub fn stacks(self) -> bool {
        matches!(
            self,
            Ability::ComboPlus
                | Ability::AirComboPlus
                | Ability::LuckyLucky
                | Ability::MpHastera
                | Ability::FinishingPlus
        )
    }

    /// The highest value: a growth level, a copy count, or 1 for on.
    pub fn max(self) -> u8 {
        match self {
            _ if self.growth() => 4,
            Ability::ComboPlus | Ability::AirComboPlus | Ability::LuckyLucky => 3,
            Ability::MpHastera | Ability::FinishingPlus => 2,
            _ => 1,
        }
    }

    /// AP for one copy, or for a growth ability at any level.
    pub fn cost(self) -> u16 {
        match self {
            Ability::ComboPlus
            | Ability::AirComboPlus
            | Ability::LeafBracer
            | Ability::NoExperience => 1,
            Ability::AerialRecovery
            | Ability::Scan
            | Ability::MagicLockOn
            | Ability::ItemBoost
            | Ability::QuickRun
            | Ability::HighJump
            | Ability::Guard
            | Ability::NegativeCombo
            | Ability::Slapshot
            | Ability::DodgeSlash
            | Ability::SlideDash
            | Ability::AerialSweep
            | Ability::AerialSpiral
            | Ability::HorizontalSlash
            | Ability::FlashStep
            | Ability::AerialDive
            | Ability::VicinityBreak => 2,
            Ability::DodgeRoll
            | Ability::AerialDodge
            | Ability::Glide
            | Ability::GuardBreak
            | Ability::Explosion
            | Ability::AerialFinish
            | Ability::RetaliatingSlash
            | Ability::MagnetBurst
            | Ability::FireBoost
            | Ability::MpRage
            | Ability::MpHaste
            | Ability::Defender => 3,
            Ability::UpperSlash
            | Ability::Counterguard
            | Ability::ComboMaster
            | Ability::AirComboBoost
            | Ability::ExperienceBoost
            | Ability::Jackpot
            | Ability::BlizzardBoost
            | Ability::MpHastera
            | Ability::SecondChance
            | Ability::OnceMore
            | Ability::CombinationBoost => 4,
            Ability::FinishingPlus
            | Ability::FinishingLeap
            | Ability::ComboBoost
            | Ability::BerserkCharge
            | Ability::LuckyLucky
            | Ability::ThunderBoost
            | Ability::MpHastega
            | Ability::DamageControl
            | Ability::TrinityLimit => 5,
        }
    }
}

/// Each ability's value: 0 off; a growth level, a copy count, or 1 on.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Abilities {
    #[serde_as(as = "[_; SLOTS]")]
    values: [u8; SLOTS],
}

impl Default for Abilities {
    /// Nothing: Jack's start kit is C00's grant, owned once its record is
    /// set and switched on from the Abilities screen.
    fn default() -> Self {
        Self::empty()
    }
}

const SIDECAR_MAGIC: &[u8; 8] = b"LTKH2AB3";
const SIDECAR_MAGIC_V2: &[u8; 8] = b"LTKH2AB2";
const SIDECAR_MAGIC_V1: &[u8; 8] = b"LTKH2AB1";

impl Abilities {
    /// Every ability off.
    pub const fn empty() -> Self {
        Self { values: [0; SLOTS] }
    }

    pub fn value(&self, ability: Ability) -> u8 {
        self.values[ability.slot()]
    }

    /// One more level or copy of `ability`, or the ability itself, up to its
    /// maximum.
    pub fn raise(&mut self, ability: Ability) {
        let value = &mut self.values[ability.slot()];
        *value = (*value + 1).min(ability.max());
    }

    /// These abilities held to `limits` (each ability's owned value) and to
    /// `capacity` AP: each value past its limit drops to it, then abilities
    /// are switched off from the last on the screen until the AP fits.
    /// Returns whether anything changed.
    pub fn clamp(&mut self, limits: &Abilities, capacity: u16) -> bool {
        let before = *self;
        for ability in Ability::ALL {
            let slot = ability.slot();
            self.values[slot] = self.values[slot].min(limits.value(ability));
        }
        for ability in Ability::ALL.iter().rev() {
            if self.ap_used() <= capacity {
                break;
            }
            self.values[ability.slot()] = 0;
        }
        for (slot, value) in self.values.iter_mut().enumerate() {
            if !Ability::ALL.iter().any(|a| a.slot() == slot) {
                *value = 0;
            }
        }
        *self != before
    }

    /// AP this ability takes at `value`.
    pub fn cost_at(ability: Ability, value: u8) -> u16 {
        if value == 0 {
            0
        } else if ability.stacks() {
            ability.cost() * u16::from(value)
        } else {
            ability.cost()
        }
    }

    pub fn ap_used(&self) -> u16 {
        Ability::ALL
            .iter()
            .map(|a| Self::cost_at(*a, self.value(*a)))
            .sum()
    }

    /// Sets `ability` to `value` when it is in range and `capacity` AP
    /// allows it; returns whether it changed.
    pub fn set(&mut self, ability: Ability, value: u8, capacity: u16) -> bool {
        if value > ability.max() || value == self.value(ability) {
            return false;
        }
        let used = self.ap_used() - Self::cost_at(ability, self.value(ability))
            + Self::cost_at(ability, value);
        if used > capacity && used > self.ap_used() {
            return false;
        }
        self.values[ability.slot()] = value;
        true
    }

    /// The ability KH2's ability item `item` gives, where the mod has it.
    pub fn of_item(item: u16) -> Option<Ability> {
        Some(match item {
            162 => Ability::ComboPlus,
            163 => Ability::AirComboPlus,
            390 => Ability::ComboBoost,
            391 => Ability::AirComboBoost,
            393 => Ability::FinishingPlus,
            394 => Ability::NegativeCombo,
            539 => Ability::ComboMaster,
            158 => Ability::AerialRecovery,
            395 => Ability::BerserkCharge,
            401 => Ability::ExperienceBoost,
            402 => Ability::LeafBracer,
            403 => Ability::MagicLockOn,
            404 => Ability::NoExperience,
            406 => Ability::Jackpot,
            407 => Ability::LuckyLucky,
            408 => Ability::FireBoost,
            409 => Ability::BlizzardBoost,
            410 => Ability::ThunderBoost,
            411 => Ability::ItemBoost,
            412 => Ability::MpRage,
            413 => Ability::MpHaste,
            414 => Ability::Defender,
            415 => Ability::SecondChance,
            416 => Ability::OnceMore,
            421 => Ability::MpHastera,
            422 => Ability::MpHastega,
            542 => Ability::DamageControl,
            198 => Ability::TrinityLimit,
            400 => Ability::CombinationBoost,
            _ => return None,
        })
    }

    /// These abilities with one more copy of ability item `item` from
    /// equipment: each copy adds once, whatever its cap or AP. Items the
    /// mod does not have add nothing.
    pub fn with_item(mut self, item: u16) -> Self {
        if let Some(ability) = Self::of_item(item) {
            let value = &mut self.values[ability.slot()];
            *value = value.saturating_add(1);
        }
        self
    }

    /// Ground and air combo limits: 3, plus Combo Plus or Air Combo Plus,
    /// less Negative Combo, at least 1.
    pub fn ground_limit(&self) -> u8 {
        (3 + self.value(Ability::ComboPlus))
            .saturating_sub(self.value(Ability::NegativeCombo))
            .max(1)
    }

    pub fn air_limit(&self) -> u8 {
        (3 + self.value(Ability::AirComboPlus))
            .saturating_sub(self.value(Ability::NegativeCombo))
            .max(1)
    }

    /// Finishers a combo may hold: one, plus a copy of Finishing Plus each.
    pub fn finishers(&self) -> u8 {
        1 + self.value(Ability::FinishingPlus)
    }

    /// Combo Boost or Air Combo Boost: a finisher gains this many percent
    /// per hit of the combo, the count held to the limit.
    pub fn combo_boost(&self, air: bool) -> u16 {
        u16::from(self.value(if air {
            Ability::AirComboBoost
        } else {
            Ability::ComboBoost
        })) * 10
    }

    /// Combo Master: a swing chains whether or not it hit.
    pub fn combo_master(&self) -> bool {
        self.value(Ability::ComboMaster) > 0
    }

    /// Copies of a support ability in effect (0 when off).
    pub fn copies(&self, ability: Ability) -> u32 {
        u32::from(self.value(ability))
    }

    /// Defender: the defence Jack gains while in a pinch.
    pub fn defender(&self, support: &Support, hp: u32, hp_max: u32) -> u16 {
        if pinch(hp, hp_max) {
            support
                .defender
                .saturating_mul(u16::from(self.value(Ability::Defender)))
        } else {
            0
        }
    }

    /// Damage Control: a hit's damage once Jack's HP is at or below the
    /// covered share of his maximum (the share grows per copy), else as is.
    pub fn damage_control(&self, support: &Support, damage: i32, hp: u32, hp_max: u32) -> i32 {
        let share = support.damage_control * self.copies(Ability::DamageControl) as f32;
        if (hp_max as f32 * share) as i64 >= i64::from(hp) {
            ((i64::from(damage) * i64::from(support.damage_control_percent) + 99) / 100) as i32
        } else {
            damage
        }
    }

    /// Second Chance and Once More: the damage a hit may take so that Jack
    /// keeps 1 HP. Second Chance holds when he had at least 2 HP; Once More
    /// when the hit lands while he is already reeling from one.
    pub fn hold_one_hp(&self, hp: u32, damage: u32, reeling: bool) -> u32 {
        if hp == 0 || damage < hp {
            return damage;
        }
        let second_chance = self.value(Ability::SecondChance) > 0 && hp >= 2;
        let once_more = self.value(Ability::OnceMore) > 0 && reeling;
        if second_chance || once_more {
            hp - 1
        } else {
            damage
        }
    }

    /// Experience Boost and No Experience: the experience a defeated enemy
    /// gives while Jack has `hp` of `hp_max`.
    pub fn experience(&self, support: &Support, experience: u32, hp: u32, hp_max: u32) -> u32 {
        if self.value(Ability::NoExperience) > 0 {
            return 0;
        }
        let copies = self.copies(Ability::ExperienceBoost);
        if copies > 0 && hp_max > 0 && hp as f32 / hp_max as f32 <= support.experience_boost_hp {
            experience.saturating_mul(1 + copies)
        } else {
            experience
        }
    }

    /// Item Boost: the percentage a battle healing item Jack uses restores
    /// of its own amount.
    pub fn item_heal_percent(&self, support: &Support) -> u32 {
        100 + u32::from(support.item_boost) * self.copies(Ability::ItemBoost)
    }

    /// Item Boost applied to a fixed healing amount, rounded up.
    pub fn item_heal(&self, support: &Support, amount: u32) -> u32 {
        ((u64::from(amount) * u64::from(self.item_heal_percent(support)) + 99) / 100)
            .min(u64::from(u32::MAX)) as u32
    }

    /// MP Haste, MP Hastera and MP Hastega: how fast MP Charge runs down, as
    /// a multiple of its normal rate. The magic port divides the charge
    /// time by it (each tick takes `rate` ticks off the remaining charge).
    pub fn mp_charge_rate(&self, support: &Support) -> f32 {
        let mut rate = 1.0;
        for (ability, step) in [
            (Ability::MpHaste, support.mp_haste[0]),
            (Ability::MpHastera, support.mp_haste[1]),
            (Ability::MpHastega, support.mp_haste[2]),
        ] {
            for _ in 0..self.value(ability) {
                rate += step;
            }
        }
        rate
    }

    /// MP Rage: the MP Jack regains when a hit takes `damage` HP of his
    /// `hp_max`. The magic port calls it for every hit that lowers HP and
    /// adds the result only while MP Charge is not running.
    pub fn mp_rage(&self, support: &Support, damage: u32, hp_max: u32) -> u32 {
        if hp_max == 0 || damage == 0 {
            return 0;
        }
        let mut rage = 0.0f32;
        for _ in 0..self.value(Ability::MpRage) {
            rage += support.mp_rage;
        }
        (damage as f32 / hp_max as f32 * rage) as u32
    }

    /// Fire, Blizzard and Thunder Boost: the percentage an attack of
    /// `element` deals, applied by [`Self::boost_element`].
    pub fn element_boost(&self, support: &Support, element: MagicElement) -> u32 {
        let ability = match element {
            MagicElement::Fire => Ability::FireBoost,
            MagicElement::Blizzard => Ability::BlizzardBoost,
            MagicElement::Thunder => Ability::ThunderBoost,
        };
        100 + u32::from(support.element_boost) * self.copies(ability)
    }

    /// An attack's damage after the boost for its element, rounded up. The
    /// magic port calls it for Jack's Fire, Blizzard and Thunder attacks
    /// after the damage formula.
    pub fn boost_element(&self, support: &Support, element: MagicElement, damage: i32) -> i32 {
        ((i64::from(damage) * i64::from(self.element_boost(support, element)) + 99) / 100) as i32
    }

    /// Magic Lock-On: casting Fire, Blizzard, Thunder or Magnet without a
    /// target locks on to the nearest one first.
    pub fn magic_lock_on(&self) -> bool {
        self.value(Ability::MagicLockOn) > 0
    }

    /// Leaf Bracer: Cure cast on Jack himself is not interrupted by hits
    /// while its own protection lasts.
    pub fn leaf_bracer(&self) -> bool {
        self.value(Ability::LeafBracer) > 0
    }

    /// Berserk Charge, while MP Charge runs: strength Jack's physical
    /// attacks gain.
    pub fn berserk_strength(&self, support: &Support, mp_charging: bool) -> u16 {
        if mp_charging {
            support
                .berserk_strength
                .saturating_mul(u16::from(self.value(Ability::BerserkCharge)))
        } else {
            0
        }
    }

    /// Berserk Charge, while MP Charge runs: a combo never reaches its
    /// limit, so it goes on without a finisher.
    pub fn endless_combo(&self, mp_charging: bool) -> bool {
        mp_charging && self.value(Ability::BerserkCharge) > 0
    }

    /// Trinity Limit: the limit command is learned.
    pub fn trinity_limit(&self) -> bool {
        self.value(Ability::TrinityLimit) > 0
    }

    /// Combination Boost: how fast a running limit's time runs down, each
    /// copy multiplying it.
    pub fn limit_drain_rate(&self, support: &Support) -> f32 {
        let mut rate = 1.0;
        for _ in 0..self.value(Ability::CombinationBoost) {
            rate *= support.combination_boost;
        }
        rate
    }

    /// The sidecar file beside a save slot.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = SIDECAR_MAGIC.to_vec();
        bytes.extend_from_slice(&self.values);
        bytes
    }

    /// The sidecar's values as stored, each held to its ability's maximum;
    /// the caller holds them to what Jack owns ([`Self::clamp`]).
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "ability file is invalid");
        let mut values = [0u8; SLOTS];
        if let Some(rest) = bytes.strip_prefix(SIDECAR_MAGIC.as_slice()) {
            values = rest.try_into().map_err(|_| invalid())?;
        } else if let Some(rest) = bytes.strip_prefix(SIDECAR_MAGIC_V2.as_slice()) {
            let old: [u8; 32] = rest.try_into().map_err(|_| invalid())?;
            values[..32].copy_from_slice(&old);
        } else if let Some(rest) = bytes.strip_prefix(SIDECAR_MAGIC_V1.as_slice()) {
            let old: [u8; 8] = rest.try_into().map_err(|_| invalid())?;
            values[..8].copy_from_slice(&old);
        } else {
            return Err(invalid());
        }
        let mut abilities = Self { values };
        for ability in Ability::ALL {
            let slot = ability.slot();
            abilities.values[slot] = abilities.values[slot].min(ability.max());
        }
        Ok(abilities)
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in self.values {
            fold(u32::from(value));
        }
    }
}

/// Mod feature `kh2-combo`: the victim's own abilities against a hit.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Protection {
    pub abilities: Abilities,
    pub support: Support,
}

/// A pinch: HP at or below a quarter of the maximum.
pub fn pinch(hp: u32, hp_max: u32) -> bool {
    hp <= hp_max / 4
}

/// The elements Fire, Blizzard and Thunder Boost raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MagicElement {
    Fire,
    Blizzard,
    Thunder,
}

/// Support abilities' magnitudes per copy, from the mod table's
/// `support_*` keys.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Support {
    /// Berserk Charge: strength during MP Charge.
    pub berserk_strength: u16,
    /// MP Haste, MP Hastera, MP Hastega: added to MP Charge's rate.
    pub mp_haste: [f32; 3],
    /// Fire, Blizzard or Thunder Boost: percent of damage added.
    pub element_boost: u16,
    /// MP Rage: MP per maximum HP lost.
    pub mp_rage: f32,
    /// Defender: defence in a pinch.
    pub defender: u16,
    /// Item Boost: percent added to a healing item.
    pub item_boost: u16,
    /// Damage Control: share of maximum HP it covers.
    pub damage_control: f32,
    /// Damage Control: percent of the damage that remains.
    pub damage_control_percent: u16,
    /// Experience Boost: share of maximum HP at or below which it counts.
    pub experience_boost_hp: f32,
    /// Combination Boost: factor on a limit's time drain.
    #[serde(default = "unit_rate")]
    pub combination_boost: f32,
}

fn unit_rate() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room for anything a test sets.
    const CAP: u16 = 999;

    /// The kit the tests start from: Dodge Roll, Aerial Dodge and Glide LV1,
    /// and Guard.
    fn kit() -> Abilities {
        let mut abilities = Abilities::empty();
        for ability in [
            Ability::DodgeRoll,
            Ability::AerialDodge,
            Ability::Glide,
            Ability::Guard,
        ] {
            abilities.raise(ability);
        }
        abilities
    }

    #[test]
    fn the_kit_costs_its_ap_and_keeps_the_default_limits() {
        let abilities = kit();
        assert_eq!(abilities.ap_used(), 3 + 3 + 3 + 2);
        assert_eq!((abilities.ground_limit(), abilities.air_limit()), (3, 3));
        assert_eq!(abilities.finishers(), 1);
        assert!(!abilities.combo_master());
    }

    #[test]
    fn copies_stack_and_negative_combo_takes_one_off_both() {
        let mut abilities = kit();
        assert!(abilities.set(Ability::ComboPlus, 2, CAP));
        assert!(abilities.set(Ability::NegativeCombo, 1, CAP));
        assert_eq!((abilities.ground_limit(), abilities.air_limit()), (4, 2));
        assert!(!abilities.set(Ability::ComboPlus, 4, CAP));
        assert!(!abilities.set(Ability::Jackpot, 1, abilities.ap_used() + 3));
        assert!(abilities.set(Ability::Jackpot, 1, abilities.ap_used() + 4));
        // Over capacity, a value may still come down.
        assert!(abilities.set(Ability::ComboPlus, 1, 0));
    }

    #[test]
    fn a_new_game_has_nothing_and_lucky_lucky_hastera_and_finishing_plus_stack() {
        assert_eq!(Abilities::default(), Abilities::empty());
        assert_eq!(Ability::LuckyLucky.max(), 3);
        assert_eq!(Ability::MpHastera.max(), 2);
        assert_eq!(Ability::FinishingPlus.max(), 2);
        let mut abilities = Abilities::empty();
        assert!(abilities.set(Ability::FinishingPlus, 2, CAP));
        assert_eq!(abilities.finishers(), 3);
        assert_eq!(abilities.ap_used(), 10);
    }

    #[test]
    fn clamp_holds_values_to_what_is_owned_and_the_capacity() {
        let mut owned = Abilities::empty();
        owned.raise(Ability::ComboPlus);
        owned.raise(Ability::Guard);
        owned.raise(Ability::DodgeRoll);
        owned.raise(Ability::DodgeRoll);
        let mut chosen = kit();
        chosen.set(Ability::ComboPlus, 3, CAP);
        chosen.set(Ability::DodgeRoll, 4, CAP);
        assert!(chosen.clamp(&owned, CAP));
        assert_eq!(chosen.value(Ability::ComboPlus), 1);
        assert_eq!(chosen.value(Ability::DodgeRoll), 2);
        assert_eq!(chosen.value(Ability::Glide), 0);
        assert_eq!(chosen.ap_used(), 1 + 2 + 3);
        // Too little AP: the later abilities on the screen go first.
        assert!(chosen.clamp(&owned, 3));
        assert_eq!(chosen.value(Ability::Guard), 1);
        assert_eq!(chosen.value(Ability::DodgeRoll), 0);
        assert_eq!(chosen.value(Ability::ComboPlus), 0);
        assert!(!chosen.clamp(&owned, 3));
    }

    #[test]
    fn an_equipment_ability_adds_one_copy_past_the_cap() {
        let mut abilities = kit();
        assert!(abilities.set(Ability::ComboPlus, 3, CAP));
        let with = abilities.with_item(162);
        assert_eq!(with.ground_limit(), 7);
        assert_eq!(abilities.with_item(394).ground_limit(), 5);
        assert_eq!(abilities.with_item(394).air_limit(), 2);
        assert_eq!(abilities.with_item(393).finishers(), 2);
        assert_eq!(abilities.with_item(391).combo_boost(true), 10);
        assert_eq!(abilities.with_item(542).value(Ability::DamageControl), 1);
        // Form Boost (not in the mod), and no ability: nothing.
        assert_eq!(abilities.with_item(398), abilities);
        assert_eq!(abilities.with_item(0), abilities);
        assert_eq!(abilities.ap_used(), with.ap_used() - 1);
    }

    #[test]
    fn the_sidecar_round_trips_and_reads_the_first_format() {
        let mut abilities = kit();
        abilities.set(Ability::HighJump, 4, CAP);
        abilities.set(Ability::FinishingPlus, 1, CAP);
        assert_eq!(
            Abilities::from_bytes(&abilities.to_bytes()).unwrap(),
            abilities
        );
        let mut old = SIDECAR_MAGIC_V1.to_vec();
        old.extend_from_slice(&[4, 1, 1, 1, 1, 0, 0, 0]);
        let read = Abilities::from_bytes(&old).unwrap();
        assert_eq!(read.value(Ability::HighJump), 4);
        assert_eq!(read.value(Ability::FinishingPlus), 0);
        assert!(Abilities::from_bytes(b"nope").is_err());
        // A value past an ability's maximum is held to it.
        let mut big = SIDECAR_MAGIC.to_vec();
        big.extend_from_slice(&[9; 64]);
        assert_eq!(
            Abilities::from_bytes(&big)
                .unwrap()
                .value(Ability::HighJump),
            4
        );
    }

    const SUPPORT: Support = Support {
        berserk_strength: 2,
        mp_haste: [0.25, 0.5, 0.75],
        element_boost: 20,
        mp_rage: 75.0,
        defender: 3,
        item_boost: 50,
        damage_control: 0.25,
        damage_control_percent: 50,
        experience_boost_hp: 0.5,
        combination_boost: 0.8,
    };

    #[test]
    fn defender_and_damage_control_count_only_in_their_hp_ranges() {
        let mut abilities = kit();
        assert!(abilities.set(Ability::Defender, 1, CAP));
        assert!(abilities.set(Ability::DamageControl, 1, CAP));
        assert_eq!(abilities.defender(&SUPPORT, 25, 100), 3);
        assert_eq!(abilities.defender(&SUPPORT, 26, 100), 0);
        assert_eq!(abilities.damage_control(&SUPPORT, 41, 25, 100), 21);
        assert_eq!(abilities.damage_control(&SUPPORT, 41, 26, 100), 41);
        let two = abilities.with_item(542);
        assert_eq!(two.damage_control(&SUPPORT, 41, 50, 100), 21);
    }

    #[test]
    fn second_chance_and_once_more_keep_one_hp() {
        let mut abilities = kit();
        assert_eq!(abilities.hold_one_hp(10, 30, true), 30);
        assert!(abilities.set(Ability::SecondChance, 1, CAP));
        assert_eq!(abilities.hold_one_hp(10, 30, false), 9);
        assert_eq!(abilities.hold_one_hp(10, 5, false), 5);
        assert_eq!(abilities.hold_one_hp(1, 30, false), 30);
        assert!(abilities.set(Ability::OnceMore, 1, CAP));
        assert_eq!(abilities.hold_one_hp(1, 30, true), 0);
    }

    #[test]
    fn experience_is_boosted_at_half_hp_and_none_overrides() {
        let mut abilities = kit();
        assert!(abilities.set(Ability::ExperienceBoost, 1, CAP));
        assert_eq!(abilities.experience(&SUPPORT, 40, 50, 100), 80);
        assert_eq!(abilities.experience(&SUPPORT, 40, 51, 100), 40);
        assert_eq!(
            abilities.with_item(401).experience(&SUPPORT, 40, 50, 100),
            120
        );
        assert!(abilities.set(Ability::NoExperience, 1, CAP));
        assert_eq!(abilities.experience(&SUPPORT, 40, 50, 100), 0);
    }

    #[test]
    fn the_magic_hooks_follow_their_copies() {
        let mut abilities = kit();
        assert_eq!(abilities.mp_charge_rate(&SUPPORT), 1.0);
        assert!(abilities.set(Ability::MpHaste, 1, CAP));
        assert!(abilities.set(Ability::MpHastega, 1, CAP));
        assert_eq!(abilities.mp_charge_rate(&SUPPORT), 2.0);
        assert_eq!(abilities.mp_rage(&SUPPORT, 10, 100), 0);
        assert!(abilities.set(Ability::MpRage, 1, CAP));
        assert_eq!(abilities.mp_rage(&SUPPORT, 10, 100), 7);
        assert_eq!(abilities.with_item(412).mp_rage(&SUPPORT, 10, 100), 15);
        assert!(abilities.set(Ability::FireBoost, 1, CAP));
        assert_eq!(
            abilities.boost_element(&SUPPORT, MagicElement::Fire, 11),
            14
        );
        assert_eq!(
            abilities.boost_element(&SUPPORT, MagicElement::Thunder, 11),
            11
        );
        assert!(!abilities.endless_combo(true));
        assert!(abilities.set(Ability::BerserkCharge, 1, CAP));
        assert!(abilities.endless_combo(true) && !abilities.endless_combo(false));
        assert_eq!(abilities.berserk_strength(&SUPPORT, true), 2);
        assert_eq!(abilities.berserk_strength(&SUPPORT, false), 0);
        assert!(!abilities.magic_lock_on() && !abilities.leaf_bracer());
    }

    #[test]
    fn combination_boost_slows_the_limit_drain_per_copy() {
        let mut abilities = kit();
        assert!(!abilities.trinity_limit());
        assert_eq!(abilities.limit_drain_rate(&SUPPORT), 1.0);
        assert!(abilities.set(Ability::CombinationBoost, 1, CAP));
        assert_eq!(abilities.limit_drain_rate(&SUPPORT), 0.8);
        let two = abilities.with_item(400);
        assert!((two.limit_drain_rate(&SUPPORT) - 0.64).abs() < 1e-6);
        assert!(abilities.set(Ability::TrinityLimit, 1, CAP) && abilities.trinity_limit());
        assert_eq!(Abilities::of_item(198), Some(Ability::TrinityLimit));
    }

    #[test]
    fn item_boost_raises_a_heal_by_half_per_copy() {
        let mut abilities = kit();
        assert_eq!(abilities.item_heal(&SUPPORT, 90), 90);
        assert!(abilities.set(Ability::ItemBoost, 1, CAP));
        assert_eq!(abilities.item_heal(&SUPPORT, 91), 137);
        assert_eq!(abilities.with_item(411).item_heal_percent(&SUPPORT), 200);
    }

    #[test]
    fn kh2_item_ids_name_their_ability_and_level() {
        assert_eq!(Ability::of_kh2_item(96), Some((Ability::HighJump, 3)));
        assert_eq!(
            Ability::of_kh2_item(273),
            Some((Ability::RetaliatingSlash, 1))
        );
        assert_eq!(Ability::of_kh2_item(1), None);
        for ability in Ability::ALL {
            assert_eq!(
                ability.kh2_items().len(),
                if ability.growth() { 4 } else { 1 }
            );
        }
    }

    #[test]
    fn each_page_follows_kh2s_ability_numbers() {
        for group in Group::ALL {
            let numbers: Vec<u16> = Ability::ALL
                .iter()
                .filter(|a| a.group() == group)
                .map(|a| a.kh2_items()[0])
                .collect();
            assert!(numbers.is_sorted(), "{group:?}: {numbers:?}");
        }
        assert_eq!(Ability::ALL[0], Ability::Guard);
        assert_eq!(
            Ability::ALL.iter().find(|a| a.group() == Group::Support),
            Some(&Ability::Scan)
        );
    }

    #[test]
    fn every_group_lists_its_abilities_in_screen_order() {
        let order: Vec<Group> = Ability::ALL.iter().map(|a| a.group()).collect();
        let mut slots: Vec<usize> = Ability::ALL.iter().map(|a| a.slot()).collect();
        slots.sort();
        slots.dedup();
        assert_eq!(slots.len(), Ability::ALL.len());
        assert!(slots.iter().all(|slot| *slot < SLOTS));
        let mut sorted = order.clone();
        sorted.sort_by_key(|g| Group::ALL.iter().position(|x| x == g));
        assert_eq!(order, sorted);
    }
}
