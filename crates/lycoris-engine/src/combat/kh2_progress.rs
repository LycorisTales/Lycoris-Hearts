//! Mod feature `kh2-combo`: what Jack owns of the KH2 kit, derived from the
//! story beats' record flags, his level and the Strong from Start marker
//! (docs/story-integration/11, sections 3.2, 4 and 5).
//!
//! Each beat's scene shows its grants with the "Obtained" card and sets the
//! beat's record flag; nothing here is stored. Abilities, growth levels,
//! copies, spell tiers, AP capacity and max MP all follow from the records,
//! so a record set or cleared (by a scene or the debug menu) is the whole
//! change.
use super::kh2_abilities::{Abilities, Ability};
use crate::flags::EventFlags;

/// Spells in the magic port's order: Fire, Blizzard, Thunder, Cure, Magnet,
/// Reflect.
pub const SPELLS: usize = 6;
const FIRE: u8 = 0;
const BLIZZARD: u8 = 1;
const THUNDER: u8 = 2;
const CURE: u8 = 3;
const MAGNET: u8 = 4;
const REFLECT: u8 = 5;

/// The first and last beat record flags (7600-7646); 7643 among them is the
/// Strong from Start marker, not a beat.
pub const RECORD_FIRST: u32 = 7600;
pub const RECORD_LAST: u32 = 7646;
/// Set by the Strong from Start loader: Critical's kit and AP apply.
pub const STRONG_FROM_START: u32 = 7643;
/// Set by 508/4 on its 1-in-10 roll: C07 gives 10 AP instead of 1.
pub const C07_LUCKY: u32 = 4711;
/// Max MP each +10 grant adds.
pub const MP_STEP: u16 = 10;

/// One thing a beat gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// One more level or copy of an ability, or the ability itself.
    Ability(Ability),
    /// One more tier of a spell.
    Spell(u8),
    Ap(u16),
    /// Max MP +10.
    MaxMp,
}

use Ability as A;
use Grant::{Ability as Ab, Ap, MaxMp, Spell};

/// A story beat: its record flag and what it gives besides Keyblades (a
/// Keyblade is an inventory item the scene gives itself).
pub struct Beat {
    pub name: &'static str,
    pub record: u32,
    pub grants: &'static [Grant],
}

/// Every beat, in story order (doc 11 section 4). Beats that give only a
/// Keyblade are listed too, for the debug rows.
#[rustfmt::skip]
pub const BEATS: &[Beat] = &[
    Beat { name: "C00", record: 7644, grants: &[Ab(A::Guard), Ab(A::Scan), Ab(A::AerialRecovery), Ab(A::ComboMaster), Ap(10)] },
    Beat { name: "C01", record: 7600, grants: &[] },
    Beat { name: "O1", record: 7601, grants: &[] },
    Beat { name: "C02", record: 7602, grants: &[Spell(FIRE), Ab(A::SlideDash)] },
    Beat { name: "C03", record: 7603, grants: &[Spell(CURE), Ap(2)] },
    Beat { name: "C04", record: 7604, grants: &[Spell(BLIZZARD)] },
    Beat { name: "C04a", record: 7645, grants: &[] },
    Beat { name: "C04b", record: 7642, grants: &[Ab(A::DodgeRoll)] },
    Beat { name: "C05", record: 7605, grants: &[Ab(A::AerialSweep), Ap(2)] },
    Beat { name: "C06", record: 7606, grants: &[Ab(A::HighJump), Ab(A::ComboPlus), Ap(2)] },
    // C07's AP is 1, or 10 on 508/4's lucky roll (see `ap_capacity`).
    Beat { name: "C07", record: 7607, grants: &[Spell(THUNDER)] },
    Beat { name: "C08b", record: 7610, grants: &[Ab(A::UpperSlash), Ab(A::RetaliatingSlash), Ap(5)] },
    Beat { name: "O2", record: 7608, grants: &[Ab(A::AerialDive)] },
    Beat { name: "C08", record: 7609, grants: &[Ab(A::Counterguard), Ap(2)] },
    Beat { name: "C09", record: 7611, grants: &[Spell(REFLECT), Ab(A::DodgeSlash), Ap(2)] },
    Beat { name: "C10", record: 7612, grants: &[Ab(A::TrinityLimit), Ap(4)] },
    Beat { name: "C11", record: 7613, grants: &[Ab(A::QuickRun), Ab(A::AerialSpiral), Ap(2)] },
    Beat { name: "C12", record: 7614, grants: &[Ab(A::AirComboPlus), Ap(1)] },
    Beat { name: "C13", record: 7615, grants: &[Spell(MAGNET), Ab(A::AerialFinish), Ap(3)] },
    Beat { name: "O3", record: 7616, grants: &[] },
    Beat { name: "O4", record: 7617, grants: &[] },
    Beat { name: "O5", record: 7619, grants: &[] },
    Beat { name: "C14", record: 7618, grants: &[Ab(A::FinishingLeap), Ab(A::AerialDodge), Ab(A::FlashStep), Ap(7)] },
    // The route choice: only its route's Keyblade.
    Beat { name: "C15", record: 7646, grants: &[] },
    Beat { name: "R1", record: 7620, grants: &[Spell(CURE), Ab(A::DodgeRoll), Ap(3)] },
    Beat { name: "R2", record: 7621, grants: &[Spell(FIRE), Ab(A::VicinityBreak), MaxMp] },
    Beat { name: "R3", record: 7622, grants: &[Spell(BLIZZARD), Ab(A::GuardBreak), Ab(A::QuickRun), Ap(4)] },
    Beat { name: "R4", record: 7623, grants: &[Spell(THUNDER), Ab(A::HorizontalSlash), Ab(A::AerialDodge), Ab(A::ComboPlus), Ap(5)] },
    Beat { name: "R5", record: 7624, grants: &[Spell(REFLECT), Ab(A::MagnetBurst), Ab(A::HighJump), Ap(2)] },
    Beat { name: "R6", record: 7625, grants: &[Spell(FIRE), Spell(MAGNET), Ab(A::Glide), Ab(A::AirComboPlus), Ap(3)] },
    Beat { name: "O6", record: 7626, grants: &[MaxMp] },
    Beat { name: "R7", record: 7627, grants: &[Ab(A::Glide), Ab(A::DodgeRoll), Ap(5)] },
    Beat { name: "R8", record: 7628, grants: &[Spell(THUNDER), Ab(A::Explosion), Ab(A::OnceMore), Ab(A::ComboPlus), MaxMp, Ap(6)] },
    Beat { name: "R8a", record: 7629, grants: &[] },
    Beat { name: "R9a", record: 7630, grants: &[Ab(A::Slapshot)] },
    Beat { name: "R9", record: 7631, grants: &[Spell(REFLECT), Ab(A::AerialDodge), Ab(A::HighJump), Ap(1)] },
    Beat { name: "R10", record: 7632, grants: &[Spell(MAGNET), Ab(A::SecondChance), Ab(A::QuickRun), MaxMp, Ap(5)] },
    Beat { name: "R11", record: 7633, grants: &[Ab(A::Glide), Ab(A::AirComboPlus), Ap(1)] },
    Beat { name: "P1", record: 7634, grants: &[Ap(4)] },
    Beat { name: "P2", record: 7635, grants: &[Ab(A::HighJump), Spell(CURE)] },
    Beat { name: "P3", record: 7636, grants: &[Ab(A::QuickRun), Spell(BLIZZARD)] },
    Beat { name: "P4", record: 7637, grants: &[Ab(A::DodgeRoll)] },
    Beat { name: "P5", record: 7638, grants: &[Ab(A::Glide)] },
    Beat { name: "P6", record: 7639, grants: &[Ab(A::AerialDodge)] },
    Beat { name: "P7", record: 7640, grants: &[] },
    // A Strong from Start run already has No Experience; one copy is all
    // it takes.
    Beat { name: "P8", record: 7641, grants: &[Ab(A::NoExperience)] },
];

/// Critical's kit on a Strong from Start run (doc 11 section 5.4), and the
/// AP it adds to C00's (50 in place of KH2's 2).
const STRONG_KIT: &[Grant] = &[
    Ab(A::FinishingPlus),
    Ab(A::LuckyLucky),
    Ab(A::LuckyLucky),
    Ab(A::MpHastera),
    Ab(A::NoExperience),
];
const STRONG_AP: u16 = 48;

/// Support abilities learned by level, KH2's sword path as moved by doc 11
/// section 5.1. Each adds a copy, so on a Strong from Start run levels 33,
/// 41 and 49 give a further Lucky Lucky, MP Hastera and Finishing Plus.
pub const LEVEL_ABILITIES: &[(u8, Ability)] = &[
    (7, A::ComboBoost),
    (9, A::ExperienceBoost),
    (12, A::MagicLockOn),
    (15, A::MpHaste),
    (17, A::ItemBoost),
    (20, A::LeafBracer),
    (23, A::FireBoost),
    (25, A::MpRage),
    (28, A::Defender),
    (31, A::CombinationBoost),
    (33, A::LuckyLucky),
    (36, A::AirComboBoost),
    (39, A::BlizzardBoost),
    (41, A::MpHastera),
    (44, A::NegativeCombo),
    (49, A::FinishingPlus),
    (53, A::ThunderBoost),
    (65, A::BerserkCharge),
    (73, A::Jackpot),
    (85, A::MpHastega),
    (99, A::DamageControl),
];

/// Levels that give AP: +2 each (Sora's own 33 steps), +3 on a Strong from
/// Start run.
const AP_LEVELS: [u8; 33] = [
    3, 5, 8, 11, 13, 16, 19, 21, 24, 29, 35, 37, 40, 45, 51, 55, 57, 61, 63, 67, 69, 71, 75, 77,
    79, 81, 83, 87, 89, 91, 93, 95, 97,
];
/// Levels that give a fixed +3 AP, standing in for KH2's AP Boosts.
const AP_BOOST_LEVELS: [u8; 2] = [47, 59];

/// The ability learned at `level`, if any.
pub fn level_ability(level: u8) -> Option<Ability> {
    LEVEL_ABILITIES
        .iter()
        .find(|(at, _)| *at == level)
        .map(|(_, ability)| *ability)
}

/// AP from levels up to `level`.
pub fn level_ap(level: u8, strong: bool) -> u16 {
    let step = if strong { 3 } else { 2 };
    let steps = AP_LEVELS.iter().filter(|at| **at <= level).count() as u16;
    let boosts = AP_BOOST_LEVELS.iter().filter(|at| **at <= level).count() as u16;
    steps * step + boosts * 3
}

/// What Jack owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owned {
    /// Per ability the highest value it may be set to: a growth level, a
    /// copy count, or 1 for an ability that is on or off. Held in an
    /// [`Abilities`] so it reads like the chosen values.
    pub abilities: Abilities,
    /// Each spell's tier, 0 (not learned) to 3.
    pub spells: [u8; SPELLS],
    pub ap: u16,
    /// Max MP over the pack's base (`mp_max`).
    pub mp_bonus: u16,
}

impl Owned {
    /// Derived from the story flags and Jack's level.
    pub fn derive(flags: &EventFlags, level: u8) -> Self {
        let mut abilities = Abilities::empty();
        let mut spells = [0u8; SPELLS];
        let mut ap = 0u16;
        let mut mp_bonus = 0u16;
        let strong = flags.get(STRONG_FROM_START);
        let mut give = |grant: &Grant| match *grant {
            Grant::Ability(ability) => abilities.raise(ability),
            Grant::Spell(spell) => {
                let tier = &mut spells[usize::from(spell)];
                *tier = (*tier + 1).min(3);
            }
            Grant::Ap(n) => ap += n,
            Grant::MaxMp => mp_bonus += MP_STEP,
        };
        for beat in BEATS.iter().filter(|beat| flags.get(beat.record)) {
            beat.grants.iter().for_each(&mut give);
        }
        if flags.get(7607) {
            give(&Ap(if flags.get(C07_LUCKY) { 10 } else { 1 }));
        }
        if strong {
            STRONG_KIT.iter().for_each(&mut give);
            give(&Ap(STRONG_AP));
        }
        for (_, ability) in LEVEL_ABILITIES.iter().filter(|(at, _)| *at <= level) {
            give(&Ab(*ability));
        }
        give(&Ap(level_ap(level, strong)));
        Self {
            abilities,
            spells,
            ap,
            mp_bonus,
        }
    }

    /// Derived from a game state: its story flags and Jack's level.
    pub fn of_state(state: &crate::game_state::PersistentGameState) -> Self {
        Self::derive(&state.flags, jack_level(state))
    }

    /// Whether `ability` is owned at all.
    pub fn has(&self, ability: Ability) -> bool {
        self.abilities.value(ability) > 0
    }

    /// The highest value `ability` may be set to.
    pub fn limit(&self, ability: Ability) -> u8 {
        self.abilities.value(ability)
    }

    /// The tier `spell` is cast at, 0 when not learned.
    pub fn spell_tier(&self, spell: u8) -> u8 {
        self.spells.get(usize::from(spell)).copied().unwrap_or(0)
    }
}

/// Jack's level (1 when his record is absent).
pub fn jack_level(state: &crate::game_state::PersistentGameState) -> u8 {
    state
        .people
        .get(1)
        .map_or(1, |person| person.prefix()[0x25].max(1))
}

/// The show-only "Obtained" card numbers (doc 11 section 3.1): item numbers
/// past the item table that name a grant instead of an item.
pub mod card {
    /// The first show-only number; every number from here to [`LAST`] shows
    /// a card and gives nothing.
    pub const FIRST: u16 = 2000;
    pub const LAST: u16 = 4999;
    /// 2000 + KH2 item id: an ability or growth level.
    pub const ABILITY: u16 = 2000;
    /// 3000 + 4 x spell + tier: a spell at a tier.
    pub const SPELL: u16 = 3000;
    /// Max MP +10.
    pub const MAX_MP: u16 = 3100;
    /// 4000 + n: n AP.
    pub const AP: u16 = 4000;

    /// What a show-only number names.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Shown {
        /// A KH2 ability item id.
        Ability(u16),
        /// A spell (0-5) and its tier (1-3).
        Spell(u8, u8),
        MaxMp,
        Ap(u16),
    }

    /// Whether `item` is a show-only number.
    pub fn is_shown(item: u16) -> bool {
        (FIRST..=LAST).contains(&item)
    }

    /// What `item` names, when it is a show-only number the mod knows.
    pub fn decode(item: u16) -> Option<Shown> {
        match item {
            MAX_MP => Some(Shown::MaxMp),
            AP..=LAST => Some(Shown::Ap(item - AP)),
            SPELL..=3023 => {
                let n = item - SPELL;
                let (spell, tier) = ((n / 4) as u8, (n % 4) as u8);
                (spell < super::SPELLS as u8 && (1..=3).contains(&tier))
                    .then_some(Shown::Spell(spell, tier))
            }
            ABILITY..=2999 => Some(Shown::Ability(item - ABILITY)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(set: &[u32]) -> EventFlags {
        let mut flags = EventFlags::from_words([0; 256]);
        for flag in set {
            flags.set(*flag, true);
        }
        flags
    }

    fn all_records() -> Vec<u32> {
        BEATS.iter().map(|beat| beat.record).collect()
    }

    #[test]
    fn a_new_game_owns_nothing_until_c00() {
        let owned = Owned::derive(&flags(&[]), 1);
        assert_eq!(owned.abilities, Abilities::empty());
        assert_eq!((owned.ap, owned.mp_bonus), (0, 0));
        let owned = Owned::derive(&flags(&[7644]), 1);
        assert!(owned.has(Ability::Guard) && owned.has(Ability::ComboMaster));
        assert!(owned.has(Ability::AerialRecovery) && !owned.has(Ability::DodgeRoll));
        assert!(owned.has(Ability::Scan));
        assert_eq!(owned.ap, 10);
        assert_eq!(owned.spells, [0; SPELLS]);
    }

    /// Doc 12's 76 and 80, with Scan's 2 AP from C00.
    #[test]
    fn story_ap_is_78_by_the_final_area_and_82_with_p1() {
        let story: Vec<u32> = all_records()
            .into_iter()
            .filter(|record| !(7634..=7641).contains(record))
            .collect();
        assert_eq!(Owned::derive(&flags(&story), 1).ap, 78);
        let mut lucky = story.clone();
        lucky.push(C07_LUCKY);
        assert_eq!(Owned::derive(&flags(&lucky), 1).ap, 87);
        assert_eq!(Owned::derive(&flags(&all_records()), 1).ap, 82);
    }

    #[test]
    fn level_ap_matches_the_table() {
        assert_eq!(level_ap(1, false), 0);
        assert_eq!(level_ap(23, false), 16);
        assert_eq!(level_ap(45, false), 28);
        assert_eq!(level_ap(47, false), 31);
        assert_eq!(level_ap(59, false), 40);
        assert_eq!(level_ap(99, false), 72);
        assert_eq!(level_ap(45, true), 42);
        assert_eq!(level_ap(99, true), 105);
    }

    /// Doc 12's 104 and 166, with Scan's 2 AP from C00.
    #[test]
    fn capacity_at_45_is_106_and_168_on_strong_from_start() {
        let story: Vec<u32> = all_records()
            .into_iter()
            .filter(|record| !(7634..=7641).contains(record))
            .collect();
        assert_eq!(Owned::derive(&flags(&story), 45).ap, 106);
        let mut strong = story.clone();
        strong.push(STRONG_FROM_START);
        assert_eq!(Owned::derive(&flags(&strong), 45).ap, 168);
        assert_eq!(Owned::derive(&flags(&all_records()), 99).ap, 154);
    }

    #[test]
    fn everything_is_owned_after_the_post_game_on_strong_from_start() {
        let mut records = all_records();
        records.push(STRONG_FROM_START);
        let owned = Owned::derive(&flags(&records), 99);
        for ability in Ability::ALL {
            assert_eq!(owned.limit(ability), ability.max(), "{ability:?}");
        }
        assert_eq!(owned.spells, [3; SPELLS]);
        assert_eq!(owned.mp_bonus, 40);
    }

    #[test]
    fn strong_from_start_adds_critical_kit_and_the_extra_copies() {
        let owned = Owned::derive(&flags(&[7644, STRONG_FROM_START]), 1);
        assert_eq!(owned.ap, 58);
        assert_eq!(owned.limit(Ability::LuckyLucky), 2);
        assert_eq!(owned.limit(Ability::FinishingPlus), 1);
        assert_eq!(owned.limit(Ability::MpHastera), 1);
        assert!(owned.has(Ability::NoExperience));
        let owned = Owned::derive(&flags(&[7644, STRONG_FROM_START]), 49);
        assert_eq!(owned.limit(Ability::LuckyLucky), 3);
        assert_eq!(owned.limit(Ability::FinishingPlus), 2);
        assert_eq!(owned.limit(Ability::MpHastera), 2);
        let first = Owned::derive(&flags(&[7644]), 49);
        assert_eq!(first.limit(Ability::LuckyLucky), 1);
        assert_eq!(first.limit(Ability::FinishingPlus), 1);
    }

    #[test]
    fn growth_levels_and_spell_tiers_follow_the_beats() {
        let owned = Owned::derive(&flags(&[7642, 7620]), 1);
        assert_eq!(owned.limit(Ability::DodgeRoll), 2);
        let owned = Owned::derive(&flags(&[7602, 7621]), 1);
        assert_eq!(owned.spell_tier(FIRE), 2);
        assert_eq!(owned.spell_tier(CURE), 0);
    }

    #[test]
    fn the_card_numbers_decode() {
        use card::{Shown, decode};
        assert_eq!(decode(2000 + 270), Some(Shown::Ability(270)));
        assert_eq!(decode(3000 + 4 * 3 + 3), Some(Shown::Spell(3, 3)));
        assert_eq!(decode(3000 + 4 * 3), None);
        assert_eq!(decode(3100), Some(Shown::MaxMp));
        assert_eq!(decode(4005), Some(Shown::Ap(5)));
        assert_eq!(decode(1999), None);
        assert!(card::is_shown(3050) && !card::is_shown(1023));
    }
}
