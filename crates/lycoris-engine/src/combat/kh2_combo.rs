//! Mod feature `kh2-combo`: Jack's ground combo follows KH2 rules from data
//! the mod's `[kh2-combo]` table carries.
//!
//! - Next hit: the KH2 attack table's walk. Entries are tested in table order
//!   and the first one that passes and differs from the playing motion wins,
//!   else the entry its fallback names.
//! - A press chains only inside the playing motion's combo window, and only if
//!   that swing has hit. From idle it starts a new combo at count 1.
//! - Hits open and close on the motion's own tick windows.
use super::kh2_abilities::{Abilities, Ability};
use std::collections::BTreeMap;
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// One live-hit window of a motion, in 60 Hz ticks from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub start: u16,
    pub end: u16,
    /// Damage scale in percent of the replaced attack's power.
    pub power: u16,
    /// 3 flinches the victim; 7 knocks it down.
    pub react: u8,
    /// Reach of the hit volume along the blade.
    pub reach: f32,
    /// The attack's kind bits: 1 a ground finisher, 2 an air finisher.
    pub kind: u8,
    /// Ticks between repeated hits inside the window (0: one hit).
    pub interval: u16,
    /// An area around Jack of `reach` all round, instead of the weapon's
    /// swing.
    pub area: bool,
    /// Draws the enemies it reaches in toward Jack instead of hurting them.
    pub pull: bool,
    /// The sound clip a landed hit plays.
    pub sound: Option<u32>,
    /// The spark category a landed hit starts (0: none), from the weapon's
    /// effect table, or the body's for an area hit; and its random spread.
    pub spark: u8,
    pub spread: u8,
    /// The collision group whose shapes strike: the weapon's, or the body's
    /// for an area hit.
    pub group: Option<u8>,
    /// How far a grounded flinch slides the victim, and a blow's launch
    /// speeds up and out (per tick); `None` with an older pack.
    pub slide: Option<f32>,
    pub blow: Option<(f32, f32)>,
    /// What a landing adds to the victim's revenge counter (KH2's attack
    /// row `+42`, docs/story-integration/08 H.4).
    pub revenge: u8,
}

/// The 416 superbosses (Baade, Kelvin, Parsec, Cepheid, Radian, Cairn,
/// Valkyrie, Lezard, Gabriel Celesta, Quasar), by character id: KH2's Data
/// Organization limit, 75.
const SUPERBOSSES: [u32; 10] = [160, 243, 266, 159, 240, 242, 238, 161, 239, 244];
/// The Ethereal Queen: Lingering Will's limit, 200.
const ETHEREAL_QUEEN: u32 = 241;

/// The revenge limit of the character with id `character` (the user's
/// choice, docs/story-integration/12 section 4.8): 200 for the Ethereal
/// Queen, 75 for the other 416 superbosses, KH2's default 100 for everyone
/// else.
pub fn revenge_limit(character: u32) -> f32 {
    if character == ETHEREAL_QUEEN {
        200.0
    } else if SUPERBOSSES.contains(&character) {
        75.0
    } else {
        100.0
    }
}

/// A KH2 swing's revenge value where the pack gives none, from KH2's attack
/// table as docs/story-integration/08 H.4 lists it: ground swings 8, air
/// swings 12, ground finishers 24, air finishers 28, the abilities' own
/// values on their main hit, and 0 for a limit, a pull, repeated hits and
/// the small hits of a multi-hit move.
pub fn default_revenge(motion: &Motion, index: usize) -> u8 {
    let Some(hit) = motion.hits.get(index) else {
        return 0;
    };
    if motion.limit || hit.pull || hit.interval != 0 {
        return 0;
    }
    let first = index == 0;
    let last = index + 1 == motion.hits.len();
    match motion.ability {
        Some(Ability::UpperSlash | Ability::GuardBreak | Ability::FinishingLeap) => 24,
        Some(Ability::Explosion) if last => 24,
        Some(Ability::MagnetBurst | Ability::AerialFinish) if last => 28,
        Some(Ability::AerialSweep) if first => 20,
        Some(Ability::AerialSpiral | Ability::AerialDive | Ability::RetaliatingSlash) if first => {
            12
        }
        Some(Ability::HorizontalSlash) if last => 12,
        Some(Ability::FlashStep | Ability::DodgeSlash) if last => 8,
        Some(
            Ability::Slapshot | Ability::SlideDash | Ability::VicinityBreak | Ability::Counterguard,
        ) => 8,
        Some(_) => 0,
        None if hit.kind & 1 != 0 => 24,
        None if hit.kind & 2 != 0 => 28,
        None if motion.air_row => 12,
        None => 8,
    }
}

impl Hit {
    /// Whether the hit knocks the victim down: the blow-away reactions, and
    /// a big single hit; repeated small hits only flinch.
    pub fn knocks_down(&self) -> bool {
        matches!(self.react, 7 | 11) || (self.react == 9 && self.interval == 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub start: u16,
    pub end: u16,
    /// Turn speed toward the target, radians per tick.
    pub rate: f32,
}

/// One entry of the attack table, with its motion's windows.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    pub name: String,
    /// The KH2 attack-table id, and the id its fallback names (-1: none).
    pub id: i16,
    pub fallback: i16,
    /// 1 against the target, 2 against any other enemy, 3 always.
    pub kind: u8,
    pub finisher: bool,
    /// Jack's attack index whose attack data this motion hits with.
    pub attack: u8,
    /// The battle motion it is baked into.
    pub slot: u8,
    /// The ability this row needs, when it needs one.
    pub ability: Option<Ability>,
    /// A row the attack-table walk never picks, started by its own press:
    /// its table id.
    pub special: Option<u8>,
    /// The limit's motion, which only the limit command starts.
    pub limit: bool,
    /// Added to the hit count for a finisher's limit test.
    pub cof: i8,
    /// An air row (Jack must be in the air), as opposed to a ground row.
    pub air_row: bool,
    /// Ticks in which the jump's height holds while the attack plays.
    pub holds: Vec<(u16, u16)>,
    pub length: u16,
    pub combo: Option<(u16, u16)>,
    pub chain: Option<(u16, u16)>,
    pub hits: Vec<Hit>,
    pub turns: Vec<Turn>,
    /// Horizontal distance band and aim-cone cosine band for kinds 1 and 2
    /// (the table stores cosines in hundred-thousandths).
    pub near: f32,
    pub far: f32,
    pub cos_min: f32,
    pub cos_max: f32,
    /// Height band of the enemy above or below (y down: negative is above),
    /// `bottom < dy <= top`.
    pub dy: Option<(f32, f32)>,
    /// The row's jump: every air attack, and a ground row that launches into
    /// the air, is a small new jump toward the target.
    pub air: Option<AirLaunch>,
}

/// An air attack's jump: height `clamp(-dy, min, max)` (or `launch` with no
/// target) and horizontal speed `clamp((distance + adjust) / rise time, lo, hi)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirLaunch {
    pub launch: f32,
    pub max: f32,
    pub min: f32,
    pub speed: (f32, f32),
    pub adjust: f32,
    /// The highest jump adds the jump's own height.
    pub raise: bool,
}

/// Jump, fall, land, Aerial Dodge and Glide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Air {
    pub jump: Move,
    /// High Jump's jump motion, when the pack baked one.
    pub high_jump: Option<Move>,
    /// Ticks into the jump motion before Jack leaves the ground.
    pub takeoff: u16,
    pub fall: Move,
    pub land: Move,
    pub dodge: Move,
    pub glide: Move,
    pub hover: Move,
    /// Jump height, gravity (per tick squared) and the fastest fall per tick.
    pub height: f32,
    pub gravity: f32,
    pub max_fall: f32,
    /// Steering speeds in the air (walk below a full stick, run at it) and
    /// the turn toward the stick, degrees per tick.
    pub walk: f32,
    pub run: f32,
    pub turn: f32,
    /// The fastest move per tick a lift carries into its fall (0 with an
    /// older pack).
    pub ledge_speed: f32,
    /// The short hop a rise is cut to when the back button is let go early.
    pub cut_height: f32,
    pub dodge_height: f32,
    pub dodge_speed: f32,
    pub glide_speed: f32,
    pub glide_inertia: f32,
    pub glide_factor: f32,
    pub glide_offset: f32,
    pub glide_max_descent: f32,
    /// A glide or hover starts above this height...
    pub glide_min_height: f32,
    /// ...and ends below this one.
    pub glide_end_height: f32,
    /// Degrees per tick.
    pub glide_turn: f32,
    /// Jack's aim point for air attacks: its rise above his feet and its
    /// radius (`None` with an older pack: his feet and move radius).
    pub point: Option<(f32, f32)>,
    /// Aerial Recovery, when the pack baked it.
    pub recover: Option<Recover>,
    /// Quick Run's motions, when the pack baked them.
    pub quick_run: Option<QuickRunMoves>,
}

/// Aerial Recovery: out of a blow, a jump of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recover {
    pub motion: Move,
    /// The jump's height and its speed toward the stick, per tick.
    pub height: f32,
    pub speed: f32,
    /// Ticks into the blow from which it answers.
    pub after: u16,
    /// Ticks from its start that Jack cannot be hit.
    pub invincible: u16,
}

/// Quick Run's dash and its slow-down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickRunMoves {
    pub run: Move,
    pub end: Move,
    /// The roll's tick at which a held Square turns it into a run.
    pub from_roll: Option<u16>,
    /// The slow-down's tick at which the run stops floating and gravity
    /// takes Jack again.
    pub float_end: u16,
}

/// Quick Run's values at one level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickRunLevel {
    /// Ticks the run lasts while Square is held.
    pub hold: f32,
    /// Speed per tick at the start.
    pub speed: f32,
    /// Speed kept each frame while held, and after.
    pub damping: f32,
    pub release: f32,
    /// Ticks of invincibility from the start.
    pub invincible: u16,
}

/// One defensive motion: the battle motion it is baked into, its length, and
/// the tick from which another action may cut in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Move {
    pub motion: u8,
    pub length: u16,
    pub cancel: u16,
    /// The tick a looping motion goes on from at its end (0: its start).
    pub lap: u16,
}

/// Guard and Dodge Roll (Square: standing guards, moving rolls).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Defense {
    pub roll: Move,
    /// Ticks of invincibility from the roll's start.
    pub roll_invincible: u16,
    pub guard: Move,
    /// Ticks the guard blocks.
    pub guard_window: (u16, u16),
    pub success: Move,
    /// Ticks of invincibility after a block.
    pub success_invincible: u16,
}

/// The Keyblade weapon class: equipping a weapon of it switches KH2 combat
/// on; every other class keeps Jack's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keyblades {
    pub class: u8,
    /// Jack's battle set with a Keyblade, and the one his outfit 3 takes.
    pub set: u16,
    pub outfit_set: u16,
    /// The item rows that hold Keyblades.
    pub first_item: u16,
    pub last_item: u16,
    /// The class whose attack data, attach node and script answers a
    /// Keyblade reads.
    pub base_class: u8,
}

impl Keyblades {
    /// The `keyblade_*` keys of the `[kh2-combo]` table; `None` without them.
    pub fn from_settings(settings: &BTreeMap<String, i64>) -> io::Result<Option<Self>> {
        let Some(class) = settings.get("keyblade_class").copied() else {
            return Ok(None);
        };
        let get = |key: &str| {
            settings
                .get(key)
                .copied()
                .ok_or_else(|| invalid(format!("kh2-combo is missing `{key}`")))
        };
        let byte = |value: i64, key: &str| {
            u8::try_from(value)
                .ok()
                .filter(|value| (1..=15).contains(value))
                .ok_or_else(|| invalid(format!("kh2-combo `{key}` must be a class 1 to 15")))
        };
        let word = |key: &str| {
            u16::try_from(get(key)?).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
        };
        let keyblades = Self {
            class: byte(class, "keyblade_class")?,
            set: word("keyblade_set")?,
            outfit_set: word("keyblade_outfit_set")?,
            first_item: word("keyblade_first")?,
            last_item: word("keyblade_last")?,
            base_class: byte(get("keyblade_base_class")?, "keyblade_base_class")?,
        };
        if keyblades.first_item > keyblades.last_item || keyblades.base_class == keyblades.class {
            return Err(invalid(
                "kh2-combo Keyblade rows or classes are inconsistent",
            ));
        }
        Ok(Some(keyblades))
    }

    /// Whether item `item` sits in the Keyblade rows.
    pub fn holds(&self, item: u16) -> bool {
        (self.first_item..=self.last_item).contains(&item)
    }

    /// The class `class` reads as where the game indexes by class.
    pub fn alias(&self, class: u8) -> u8 {
        if class == self.class {
            self.base_class
        } else {
            class
        }
    }
}

/// Jack's battle set for weapon class `class` in outfit `odd_model` (the odd
/// model of the outfit): his class's own set, or set 5 in outfit 3; a
/// Keyblade has its own set for each.
pub fn jack_battle_set(class: u8, odd_model: u8, keyblades: Option<&Keyblades>) -> u16 {
    match keyblades {
        Some(keyblades) if class == keyblades.class => {
            if odd_model == 3 {
                keyblades.outfit_set
            } else {
                keyblades.set
            }
        }
        _ if odd_model == 3 => 5,
        _ => u16::from(class),
    }
}

/// The whole feature's data, in attack-table order.
#[derive(Debug, Clone, PartialEq)]
pub struct Data {
    pub motions: Vec<Motion>,
    /// Hits a combo holds before the finisher (KH2's default ground limit).
    pub limit: u8,
    pub defense: Option<Defense>,
    pub air: Option<Air>,
    /// Growth abilities' values per level (LV1, LV2, LV3, MAX).
    pub levels: Option<Levels>,
    /// Support abilities' magnitudes, when the table carries them.
    pub support: Option<super::kh2_abilities::Support>,
    /// Sounds by battle motion, in tick order.
    pub cues: BTreeMap<u8, Vec<Cue>>,
    /// The weapon trail, when the table carries one.
    pub trail: Option<super::kh2_trail::Trail>,
    /// The attack effects the motions start, when the table carries any.
    pub casters: Option<super::kh2_casters::Casters>,
    /// Hit shapes by (area, group): the body's groups for area hits, the
    /// weapon's otherwise.
    pub shapes: BTreeMap<(bool, u8), Vec<Shape>>,
    /// How struck enemies move, when the table carries it.
    pub knock: Option<KnockRules>,
    /// The Keyblade class; without it KH2 combat never switches on.
    pub keyblade: Option<Keyblades>,
    /// Each Keyblade's own weapon data, by item.
    pub keyblade_sets: BTreeMap<u16, KeybladeSet>,
    /// The spells, when the table carries them.
    pub magic: Option<super::kh2_magic::Magic>,
    /// The limit Jack runs alone, when the table carries it.
    pub limit_attack: Option<super::kh2_limit::LimitData>,
    /// The Ether, when the mod adds it.
    pub ether: Option<super::kh2_ether::Ether>,
    /// Scan's HP per bar by enemy level, when the table carries it.
    pub scan: Option<super::kh2_scan::Scale>,
}

/// The bank the motions' and hits' sounds name for the weapon's own; the
/// equipped Keyblade's bank plays in its place.
pub const WEAPON_BANK: u32 = 500;

/// One Keyblade's own weapon data: `keyblade<item>_bank`, `_ability`,
/// `_shape_w<group>_...` and `_reach_w<group>` (lengths in thousandths, the
/// reach whole). Groups it does not list strike with the default weapon's.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeybladeSet {
    /// The sound bank standing for [`WEAPON_BANK`].
    pub bank: Option<u32>,
    /// The ability item it gives (0: none).
    pub ability: u16,
    pub shapes: BTreeMap<u8, Vec<Shape>>,
    pub reach: BTreeMap<u8, f32>,
}

/// The `keyblade<item>_...` keys by item.
fn keyblade_sets(settings: &BTreeMap<String, i64>) -> io::Result<BTreeMap<u16, KeybladeSet>> {
    let mut sets: BTreeMap<u16, KeybladeSet> = BTreeMap::new();
    for (key, &value) in settings {
        let Some(rest) = key.strip_prefix("keyblade") else {
            continue;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (Ok(item), Some(name)) = (
            rest[..digits].parse::<u16>(),
            rest[digits..].strip_prefix('_'),
        ) else {
            continue;
        };
        let set = sets.entry(item).or_default();
        let number =
            || u16::try_from(value).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")));
        if name == "bank" {
            set.bank = Some(u32::from(number()?));
        } else if name == "ability" {
            set.ability = number()?;
        } else if let Some(group) = name
            .strip_prefix("reach_w")
            .and_then(|group| group.parse::<u8>().ok())
        {
            set.reach.insert(group, value as f32);
        }
    }
    for (&item, set) in sets.iter_mut() {
        set.shapes = shapes_with(settings, &format!("keyblade{item}_shape_"))?
            .into_iter()
            .filter(|((area, _), _)| !area)
            .map(|((_, group), list)| (group, list))
            .collect();
    }
    Ok(sets)
}

/// How a struck enemy moves: a grounded flinch slides it, a blow throws it.
/// Speeds are per tick; the rules step once every [`FRAME_TICKS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KnockRules {
    /// A slide starts at its distance times this per tick...
    pub slide_speed: f32,
    /// ...keeps this much of it per tick...
    pub slide_keep: f32,
    /// ...and ends once slower than this.
    pub slide_stop: f32,
    /// A blow keeps this much of its speed across each step, never under
    /// `blow_least` of its first speed.
    pub blow_keep: f32,
    pub blow_least: f32,
    /// While rising a blow keeps this much of its upward speed each step.
    pub blow_rise_keep: f32,
    /// Added downward each step.
    pub gravity: f32,
    /// The most a jump arc falls in one tick; `None` from a pack without it.
    pub jump_max_fall: Option<f32>,
}

impl KnockRules {
    /// What reaction `react` does to the victim's movement.
    pub fn mode(react: u8) -> KnockMode {
        match react {
            1 | 12 => KnockMode::Slide,
            3 | 6 | 8 | 10 | 13 | 16 | 18 => KnockMode::Flinch,
            4 | 7 | 9 | 11 | 15 | 17 => KnockMode::Blow,
            _ => KnockMode::Still,
        }
    }
}

/// The victim movement of a reaction kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnockMode {
    /// Not moved by the hit.
    Still,
    /// Slides along the ground.
    Slide,
    /// Flinches; on the ground it slides as well.
    Flinch,
    /// Thrown up and out.
    Blow,
}

/// A struck enemy's movement in progress (y down).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Knock {
    /// Level unit direction from the attacker to the victim.
    pub direction: [f32; 2],
    /// A slide's speed, or a blow's speed across.
    pub speed: f32,
    /// A blow's upward speed (negative up); `None` for a slide.
    pub rise: Option<f32>,
    /// The least speed across a blow keeps.
    pub least: f32,
    pub tick: u32,
    /// The blow has left the ground.
    pub airborne: bool,
    /// A jump arc in place of a blow: it rises on the jump curve, then
    /// falls, carrying a velocity across that slows every tick.
    pub arc: Option<JumpArc>,
}

/// A jump arc's progress (y down, lengths in Jack's units, per tick).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JumpArc {
    pub height: f32,
    /// Ticks to the top.
    pub period: f32,
    pub t: f32,
    /// Height reached, from the start.
    pub y: f32,
    /// Velocity across (x, z) and its share kept each tick.
    pub carry: [f32; 2],
    pub keep: f32,
}

/// The jump curve at `t` ticks from its start (y down, from 0): an eased
/// rise of `height` over `period` ticks, then a fall under `gravity`.
pub fn jump_curve(height: f32, period: f32, t: f32, gravity: f32) -> f32 {
    use std::f32::consts::FRAC_PI_2;
    if t < period && period > 0.0 {
        let eased = ((t / period) * FRAC_PI_2).sin() * FRAC_PI_2;
        -height * eased.sin()
    } else {
        let fall = t - period;
        -height + gravity * fall * fall / 2.0
    }
}

impl Knock {
    /// A slide of `distance` along `direction`; `None` when too short to move.
    pub fn slide(rules: &KnockRules, direction: [f32; 2], distance: f32) -> Option<Self> {
        let (direction, distance) = if distance < 0.0 {
            ([-direction[0], -direction[1]], -distance)
        } else {
            (direction, distance)
        };
        let speed = distance * rules.slide_speed;
        (speed > 0.0).then_some(Self {
            direction,
            speed,
            ..Self::default()
        })
    }

    /// A blow thrown `up` and `out` along `direction`.
    pub fn blow(rules: &KnockRules, direction: [f32; 2], up: f32, out: f32) -> Self {
        Self {
            direction,
            speed: out,
            rise: Some(-up),
            least: out.abs() * rules.blow_least,
            ..Self::default()
        }
    }

    /// A jump of `height` carrying `carry` (x, z per tick) across, which
    /// keeps `keep` of itself each tick.
    pub fn jump(rules: &KnockRules, height: f32, carry: [f32; 2], keep: f32) -> Self {
        let height = height.max(0.0);
        let period = if rules.gravity > 0.0 {
            (2.0 * height / rules.gravity).sqrt()
        } else {
            0.0
        };
        Self {
            arc: Some(JumpArc {
                height,
                period,
                carry,
                keep,
                ..JumpArc::default()
            }),
            ..Self::default()
        }
    }

    /// Whether it sets the victim's height (a blow or a jump).
    pub fn lifts(&self) -> bool {
        self.rise.is_some() || self.arc.is_some()
    }

    /// This tick's move (x, y, z), given whether the victim is off the
    /// ground; `None` once it is over. The rules step on the first tick of
    /// each frame.
    pub fn next(&mut self, rules: &KnockRules, in_air: bool) -> Option<[f32; 3]> {
        let step = self.tick % u32::from(FRAME_TICKS) == 0;
        self.tick += 1;
        if let Some(arc) = self.arc.as_mut() {
            if self.airborne && !in_air {
                return None;
            }
            self.airborne |= in_air;
            arc.t += 1.0;
            let target = jump_curve(arc.height, arc.period, arc.t, rules.gravity);
            let mut dy = target - arc.y;
            if let Some(cap) = rules.jump_max_fall {
                dy = dy.min(cap);
            }
            arc.y += dy;
            if !self.airborne && dy >= 0.0 {
                return None;
            }
            arc.carry = arc.carry.map(|v| v * arc.keep);
            return Some([arc.carry[0], dy, arc.carry[1]]);
        }
        match self.rise {
            None => {
                if step && self.tick > 1 {
                    self.speed *= rules.slide_keep.powi(i32::from(FRAME_TICKS));
                }
                if self.speed < rules.slide_stop {
                    return None;
                }
                Some([
                    self.direction[0] * self.speed,
                    0.0,
                    self.direction[1] * self.speed,
                ])
            }
            Some(mut rise) => {
                if self.airborne && !in_air {
                    return None;
                }
                self.airborne |= in_air;
                if step {
                    self.speed =
                        (self.speed.abs() * rules.blow_keep).max(self.least) * self.speed.signum();
                    if rise < 0.0 {
                        rise *= rules.blow_rise_keep;
                    }
                    rise += rules.gravity;
                    self.rise = Some(rise);
                }
                // A blow that never left the ground lands as it falls.
                if !self.airborne && rise >= 0.0 {
                    return None;
                }
                Some([
                    self.direction[0] * self.speed,
                    rise,
                    self.direction[1] * self.speed,
                ])
            }
        }
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(0x4b32_4b4e);
        for value in [self.direction[0], self.direction[1], self.speed, self.least] {
            fold(value.to_bits());
        }
        fold(self.rise.map_or(0x7fc0_0001, f32::to_bits));
        fold(self.tick);
        fold(u32::from(self.airborne));
        if let Some(arc) = &self.arc {
            for value in [
                arc.height,
                arc.period,
                arc.t,
                arc.y,
                arc.carry[0],
                arc.carry[1],
                arc.keep,
            ] {
                fold(value.to_bits());
            }
        }
    }
}

/// The knock a landed hit starts on its victim, along `direction` (level,
/// attacker to victim). `moves`: the battle lets the victim move at all;
/// `held`: its hit-back resistance stopped the hit's push. A blow ignores
/// that resistance (only resisting the element cancels a reaction, and the
/// battle's damage already answers for that); a slide or a flinch's slide
/// needs the victim on the ground and free to be pushed back.
pub fn knock_for(
    rules: &KnockRules,
    hit: &Hit,
    direction: [f32; 2],
    grounded: bool,
    moves: bool,
    held: bool,
) -> Option<Knock> {
    if !moves {
        return None;
    }
    match KnockRules::mode(hit.react) {
        KnockMode::Blow => hit
            .blow
            .map(|(up, out)| Knock::blow(rules, direction, up, out)),
        KnockMode::Slide | KnockMode::Flinch if grounded && !held => hit
            .slide
            .and_then(|distance| Knock::slide(rules, direction, distance)),
        _ => None,
    }
}

/// `knock_*` and `blow_*` (thousandths).
fn knock_rules(settings: &BTreeMap<String, i64>) -> Option<KnockRules> {
    let milli = |key: &str| settings.get(key).map(|value| *value as f32 / 1000.0);
    Some(KnockRules {
        slide_speed: milli("knock_slide_speed")?,
        slide_keep: milli("knock_slide_keep")?,
        slide_stop: milli("knock_slide_stop")?,
        blow_keep: milli("knock_blow_keep")?,
        blow_least: milli("knock_blow_least")?,
        blow_rise_keep: milli("knock_blow_rise_keep")?,
        gravity: milli("air_gravity")?,
        jump_max_fall: milli("knock_jump_max_fall"),
    })
}

/// One hit shape of a collision group, in Jack's units: on the weapon its
/// offset runs along the blade from the grip, on the body it sits on `bone`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// 0 ellipsoid, 1 upright column, 3 sphere.
    pub kind: u8,
    /// The bone word: 0x4000 places it on the character's own place and
    /// facing, otherwise the low bits name a skeleton bone.
    pub bone: u16,
    pub offset: [f32; 3],
    /// Raised this far after placing.
    pub rise: f32,
    pub radius: f32,
    /// The vertical half size: an ellipsoid's or column's.
    pub height: f32,
}

/// A shape in the world (y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub kind: u8,
    pub radius: f32,
    pub height: f32,
    pub centre: [f32; 3],
}

impl Placed {
    pub fn sphere(centre: [f32; 3], radius: f32) -> Self {
        Self {
            kind: 3,
            radius,
            height: radius,
            centre,
        }
    }
}

/// Ellipsoid against ellipsoid or sphere: the offset scaled by the summed
/// radii across and the summed heights up and down falls inside the unit
/// sphere.
fn ellipsoids_touch(a: &Placed, b: &Placed) -> bool {
    let across = 1.0 / (a.radius + b.radius);
    let up = 1.0 / (a.height + b.height);
    let d = [
        (b.centre[0] - a.centre[0]) * across,
        (b.centre[1] - a.centre[1]) * up,
        (b.centre[2] - a.centre[2]) * across,
    ];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 1.0
}

/// Ellipsoid or sphere `a` against column `b`: apart vertically past both
/// heights misses; past the column's own height the ellipsoid's cross
/// section at that level counts.
fn ellipsoid_column(a: &Placed, b: &Placed) -> bool {
    let d = [
        b.centre[0] - a.centre[0],
        b.centre[1] - a.centre[1],
        b.centre[2] - a.centre[2],
    ];
    let dy = d[1].abs();
    if a.height + b.height <= dy {
        return false;
    }
    let limit = if b.height < dy {
        let t = (dy - b.height) / a.height;
        (1.0 - t * t).sqrt() * a.radius + b.radius
    } else {
        a.radius + b.radius
    };
    d[0] * d[0] + d[2] * d[2] < limit * limit
}

fn columns_touch(a: &Placed, b: &Placed) -> bool {
    let d = [b.centre[0] - a.centre[0], b.centre[2] - a.centre[2]];
    if a.height + b.height <= (b.centre[1] - a.centre[1]).abs() {
        return false;
    }
    let r = a.radius + b.radius;
    d[0] * d[0] + d[1] * d[1] < r * r
}

fn spheres_touch(a: &Placed, b: &Placed) -> bool {
    let d = [
        b.centre[0] - a.centre[0],
        b.centre[1] - a.centre[1],
        b.centre[2] - a.centre[2],
    ];
    let r = a.radius + b.radius;
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < r * r
}

/// Whether target shape `target` and attack shape `attack` touch, by kind
/// pair; other kinds never do.
pub fn touches(target: &Placed, attack: &Placed) -> bool {
    match (target.kind, attack.kind) {
        (0, 0 | 3) | (3, 0) => ellipsoids_touch(target, attack),
        (0 | 3, 1) => ellipsoid_column(target, attack),
        (1, 0 | 3) => ellipsoid_column(attack, target),
        (1, 1) => columns_touch(target, attack),
        (3, 3) => spheres_touch(target, attack),
        _ => false,
    }
}

/// `shape_<w|b><group>_count` and `shape_<w|b><group>_<j>_<field>` (lengths
/// in thousandths).
fn shapes(settings: &BTreeMap<String, i64>) -> io::Result<BTreeMap<(bool, u8), Vec<Shape>>> {
    shapes_with(settings, "shape_")
}

/// The same with `prefix` in place of `shape_`.
fn shapes_with(
    settings: &BTreeMap<String, i64>,
    prefix: &str,
) -> io::Result<BTreeMap<(bool, u8), Vec<Shape>>> {
    let mut out = BTreeMap::new();
    for (key, &count) in settings {
        let Some(rest) = key
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix("_count"))
        else {
            continue;
        };
        let area = match rest.as_bytes().first() {
            Some(b'b') => true,
            Some(b'w') => false,
            _ => continue,
        };
        let Ok(group) = rest[1..].parse::<u8>() else {
            continue;
        };
        let mut list = Vec::new();
        for j in 0..count.clamp(0, 64) {
            let field = |name: &str| {
                let key = format!("{prefix}{rest}_{j}_{name}");
                settings
                    .get(&key)
                    .copied()
                    .ok_or_else(|| invalid(format!("kh2-combo is missing `{key}`")))
            };
            let length = |name: &str| field(name).map(|value| value as f32 / 1000.0);
            list.push(Shape {
                kind: field("kind")?.clamp(0, 255) as u8,
                bone: field("bone")?.clamp(0, 0xffff) as u16,
                offset: [length("x")?, length("y")?, length("z")?],
                rise: length("dy")?,
                radius: length("radius")?,
                height: length("height")?,
            });
        }
        out.insert((area, group), list);
    }
    Ok(out)
}

/// The sound a motion plays at a tick from its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cue {
    pub tick: u16,
    /// The clip's key in the mod's sound bank (`bank * 1000 + sound`).
    pub sound: u32,
}

/// The pitch generator's step: a 32-bit multiply.
fn sound_random(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(0x10dcd);
    *seed
}

/// Growth ability values by level, index 0 for LV1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub high_jump: [f32; 4],
    pub dodge_height: [f32; 4],
    pub dodge_speed: [f32; 4],
    pub glide_speed: [f32; 4],
    pub glide_factor: [f32; 4],
    pub glide_offset: [f32; 4],
    pub glide_max_descent: [f32; 4],
    pub glide_inertia: [f32; 4],
    pub glide_min_height: [f32; 4],
    pub glide_end_height: [f32; 4],
    pub roll_invincible: [u16; 4],
    /// Quick Run, when the pack carries it.
    pub quick_run: Option<[QuickRunLevel; 4]>,
}

impl Data {
    /// Reads the `[kh2-combo]` integers: `limit`, `motions`, and for motion
    /// `m<i>_...` its keys (see the converter's pack writer).
    pub fn from_settings(settings: &BTreeMap<String, i64>) -> io::Result<Self> {
        let get = |key: &str| {
            settings
                .get(key)
                .copied()
                .ok_or_else(|| invalid(format!("kh2-combo is missing `{key}`")))
        };
        let opt = |key: &str| settings.get(key).copied();
        let small = |value: i64, key: &str| {
            u16::try_from(value).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
        };
        let count = get("motions")?;
        if !(1..=64).contains(&count) {
            return Err(invalid("kh2-combo `motions` must be 1 to 64"));
        }
        let mut motions: Vec<Motion> = Vec::new();
        for index in 0..count {
            let key = |name: &str| format!("m{index}_{name}");
            let window = |name: &str| -> io::Result<Option<(u16, u16)>> {
                match (
                    opt(&key(&format!("{name}_start"))),
                    opt(&key(&format!("{name}_end"))),
                ) {
                    (Some(start), Some(end)) => Ok(Some((small(start, name)?, small(end, name)?))),
                    _ => Ok(None),
                }
            };
            let mut hits = Vec::new();
            for hit in 0.. {
                let hk = |name: &str| key(&format!("hit{hit}_{name}"));
                let Some(start) = opt(&hk("start")) else {
                    break;
                };
                hits.push(Hit {
                    start: small(start, "hit start")?,
                    end: small(get(&hk("end"))?, "hit end")?,
                    power: small(get(&hk("power"))?, "hit power")?,
                    react: get(&hk("react"))?.clamp(0, 255) as u8,
                    reach: get(&hk("reach"))? as f32,
                    kind: opt(&hk("kind")).unwrap_or(0).clamp(0, 255) as u8,
                    interval: small(opt(&hk("interval")).unwrap_or(0), "hit interval")?,
                    area: opt(&hk("area")).unwrap_or(0) != 0,
                    pull: opt(&hk("pull")).unwrap_or(0) != 0,
                    sound: opt(&hk("sound")).and_then(|clip| u32::try_from(clip).ok()),
                    spark: opt(&hk("spark")).unwrap_or(0).clamp(0, 255) as u8,
                    spread: opt(&hk("spread")).unwrap_or(0).clamp(0, 255) as u8,
                    group: opt(&hk("group")).map(|group| group.clamp(0, 255) as u8),
                    slide: opt(&hk("slide")).map(|value| value as f32 / 1000.0),
                    blow: opt(&hk("blow_up"))
                        .zip(opt(&hk("blow_out")))
                        .map(|(up, out)| (up as f32 / 1000.0, out as f32 / 1000.0)),
                    // Filled in below from the row when the pack has no value.
                    revenge: opt(&hk("revenge")).map_or(u8::MAX, |v| v.clamp(0, 254) as u8),
                });
            }
            let mut turns = Vec::new();
            for turn in 0.. {
                let tk = |name: &str| key(&format!("turn{turn}_{name}"));
                let Some(start) = opt(&tk("start")) else {
                    break;
                };
                turns.push(Turn {
                    start: small(start, "turn start")?,
                    end: small(get(&tk("end"))?, "turn end")?,
                    rate: (get(&tk("rate"))? as f32).to_radians(),
                });
            }
            let mut holds = Vec::new();
            for hold in 0.. {
                let Some(start) = opt(&key(&format!("hold{hold}_start"))) else {
                    break;
                };
                holds.push((
                    small(start, "hold start")?,
                    small(get(&key(&format!("hold{hold}_end")))?, "hold end")?,
                ));
            }
            let attack = get(&key("attack"))?.clamp(0, 9) as u8;
            motions.push(Motion {
                name: format!("m{index}"),
                id: get(&key("id"))? as i16,
                fallback: get(&key("fallback"))? as i16,
                kind: get(&key("kind"))?.clamp(0, 3) as u8,
                finisher: get(&key("finisher"))? != 0,
                attack,
                slot: opt(&key("slot")).map_or(super::action::attack_motion(attack), |slot| {
                    slot.clamp(0, 255) as u8
                }),
                ability: opt(&key("ability")).and_then(|bit| Ability::from_bit(bit as u16)),
                special: opt(&key("special")).map(|id| id.clamp(0, 255) as u8),
                limit: opt(&key("limit")).unwrap_or(0) != 0,
                cof: opt(&key("cof")).unwrap_or(0).clamp(-9, 9) as i8,
                air_row: opt(&key("air_row")).unwrap_or(0) != 0,
                holds,
                length: small(get(&key("length"))?, "length")?,
                combo: window("combo")?,
                chain: window("chain")?,
                hits,
                turns,
                near: opt(&key("near")).unwrap_or(0) as f32,
                far: opt(&key("far")).unwrap_or(0) as f32,
                cos_min: opt(&key("cos_min")).unwrap_or(-100_000) as f32 / 100_000.0,
                cos_max: opt(&key("cos_max")).unwrap_or(100_000) as f32 / 100_000.0,
                dy: opt(&key("dy_bottom"))
                    .zip(opt(&key("dy_top")))
                    .map(|(b, t)| (b as f32, t as f32)),
                air: match opt(&key("launch")) {
                    Some(launch) => Some(AirLaunch {
                        launch: launch as f32,
                        max: get(&key("max_h"))? as f32,
                        min: get(&key("min_h"))? as f32,
                        speed: (get(&key("speed_lo"))? as f32, get(&key("speed_hi"))? as f32),
                        adjust: get(&key("adjust"))? as f32,
                        raise: opt(&key("raise")).unwrap_or(0) != 0,
                    }),
                    None => None,
                },
            });
            let motion = motions.last_mut().expect("just pushed");
            for index in 0..motion.hits.len() {
                if motion.hits[index].revenge == u8::MAX {
                    motion.hits[index].revenge = default_revenge(motion, index);
                }
            }
        }
        let moves = |name: &str| -> io::Result<Option<Move>> {
            let Some(motion) = opt(&format!("{name}_motion")) else {
                return Ok(None);
            };
            Ok(Some(Move {
                motion: motion.clamp(0, 255) as u8,
                length: small(get(&format!("{name}_length"))?, name)?,
                cancel: small(get(&format!("{name}_cancel"))?, name)?,
                lap: opt(&format!("{name}_loop"))
                    .map(|lap| small(lap, name))
                    .transpose()?
                    .unwrap_or(0),
            }))
        };
        // Air values are stored in thousandths.
        let milli = |key: &str| -> io::Result<f32> { Ok(get(key)? as f32 / 1000.0) };
        let air = match (
            moves("jump")?,
            moves("fall")?,
            moves("land")?,
            moves("dodge")?,
            moves("glide")?,
            moves("hover")?,
        ) {
            (Some(jump), Some(fall), Some(land), Some(dodge), Some(glide), Some(hover)) => {
                Some(Air {
                    jump,
                    high_jump: moves("high_jump")?,
                    takeoff: small(get("jump_takeoff")?, "jump_takeoff")?,
                    fall,
                    land,
                    dodge,
                    glide,
                    hover,
                    height: milli("air_height")?,
                    gravity: milli("air_gravity")?,
                    max_fall: milli("air_max_fall")?,
                    walk: milli("air_walk")?,
                    run: milli("air_run")?,
                    turn: milli("air_turn")?,
                    ledge_speed: opt("air_ledge_speed").map_or(0.0, |v| v as f32 / 1000.0),
                    point: opt("air_point_rise")
                        .zip(opt("air_point_radius"))
                        .map(|(rise, radius)| (rise as f32 / 1000.0, radius as f32 / 1000.0)),
                    cut_height: milli("air_cut_height")?,
                    dodge_height: milli("dodge_height")?,
                    dodge_speed: milli("dodge_speed")?,
                    glide_speed: milli("glide_speed")?,
                    glide_inertia: milli("glide_inertia")?,
                    glide_factor: milli("glide_factor")?,
                    glide_offset: milli("glide_offset")?,
                    glide_max_descent: milli("glide_max_descent")?,
                    glide_min_height: milli("glide_min_height")?,
                    // An older pack ends the glide where it starts.
                    glide_end_height: opt("glide_end_height")
                        .map_or(milli("glide_min_height")?, |v| v as f32 / 1000.0),
                    glide_turn: milli("glide_turn")?,
                    recover: match moves("recover")? {
                        Some(motion) => Some(Recover {
                            motion,
                            height: milli("recover_height")?,
                            speed: milli("recover_speed")?,
                            after: small(get("recover_after")?, "recover_after")?,
                            invincible: small(get("recover_invincible")?, "recover_invincible")?,
                        }),
                        None => None,
                    },
                    quick_run: match (moves("quick_run")?, moves("quick_run_end")?) {
                        (Some(run), Some(end)) => Some(QuickRunMoves {
                            run,
                            end,
                            from_roll: opt("roll_run_tick")
                                .map(|tick| small(tick, "roll_run_tick"))
                                .transpose()?,
                            float_end: opt("quick_run_float_end")
                                .map(|tick| small(tick, "quick_run_float_end"))
                                .transpose()?
                                .unwrap_or(0),
                        }),
                        _ => None,
                    },
                })
            }
            _ => None,
        };
        let levels = if opt("lv1_high_jump").is_some() {
            let row = |name: &str| -> io::Result<[f32; 4]> {
                let mut values = [0.0; 4];
                for (level, value) in values.iter_mut().enumerate() {
                    *value = milli(&format!("lv{}_{name}", level + 1))?;
                }
                Ok(values)
            };
            let mut roll_invincible = [0; 4];
            for (level, value) in roll_invincible.iter_mut().enumerate() {
                let key = format!("lv{}_roll_invincible", level + 1);
                *value = small(get(&key)?, &key)?;
            }
            Some(Levels {
                high_jump: row("high_jump")?,
                dodge_height: row("dodge_height")?,
                dodge_speed: row("dodge_speed")?,
                glide_speed: row("glide_speed")?,
                glide_factor: row("glide_factor")?,
                glide_offset: row("glide_offset")?,
                glide_max_descent: row("glide_max_descent")?,
                glide_inertia: row("glide_inertia")?,
                glide_min_height: row("glide_min_height")?,
                glide_end_height: if opt("lv1_glide_end_height").is_some() {
                    row("glide_end_height")?
                } else {
                    row("glide_min_height")?
                },
                roll_invincible,
                quick_run: if opt("lv1_run_hold").is_some() {
                    let hold = row("run_hold")?;
                    let speed = row("run_speed")?;
                    let damping = row("run_damping")?;
                    let release = row("run_release")?;
                    let mut levels = [QuickRunLevel {
                        hold: 0.0,
                        speed: 0.0,
                        damping: 0.0,
                        release: 0.0,
                        invincible: 0,
                    }; 4];
                    for (level, value) in levels.iter_mut().enumerate() {
                        let key = format!("lv{}_run_invincible", level + 1);
                        *value = QuickRunLevel {
                            hold: hold[level],
                            speed: speed[level],
                            damping: damping[level],
                            release: release[level],
                            invincible: small(get(&key)?, &key)?,
                        };
                    }
                    Some(levels)
                } else {
                    None
                },
            })
        } else {
            None
        };
        let defense = match (moves("roll")?, moves("guard")?, moves("success")?) {
            (Some(roll), Some(guard), Some(success)) => Some(Defense {
                roll,
                roll_invincible: small(get("roll_invincible")?, "roll_invincible")?,
                guard,
                guard_window: (
                    small(get("guard_window_start")?, "guard_window_start")?,
                    small(get("guard_window_end")?, "guard_window_end")?,
                ),
                success,
                success_invincible: small(get("success_invincible")?, "success_invincible")?,
            }),
            _ => None,
        };
        let support = if opt("support_defender").is_some() {
            let milli = |key: &str| -> io::Result<f32> { Ok(get(key)? as f32 / 1000.0) };
            let whole = |key: &str| -> io::Result<u16> { small(get(key)?, key) };
            Some(super::kh2_abilities::Support {
                berserk_strength: whole("support_berserk_strength")?,
                mp_haste: [
                    milli("support_mp_haste")?,
                    milli("support_mp_hastera")?,
                    milli("support_mp_hastega")?,
                ],
                element_boost: whole("support_element_boost")?,
                mp_rage: milli("support_mp_rage")?,
                defender: whole("support_defender")?,
                item_boost: whole("support_item_boost")?,
                damage_control: milli("support_damage_control")?,
                damage_control_percent: whole("support_damage_control_percent")?,
                experience_boost_hp: milli("support_experience_boost_hp")?,
                combination_boost: opt("support_combination_boost")
                    .map_or(1.0, |value| value as f32 / 1000.0),
            })
        } else {
            None
        };
        let trail = super::kh2_trail::Trail::from_settings(settings, motions.len())?;
        let casters = super::kh2_casters::Casters::from_settings(settings, motions.len())?;
        Ok(Self {
            motions,
            limit: get("limit")?.clamp(1, 9) as u8,
            defense,
            air,
            levels,
            support,
            cues: cues(settings)?,
            trail,
            casters,
            shapes: shapes(settings)?,
            knock: knock_rules(settings),
            keyblade: Keyblades::from_settings(settings)?,
            keyblade_sets: keyblade_sets(settings)?,
            magic: super::kh2_magic::Magic::from_settings(settings)?,
            limit_attack: super::kh2_limit::LimitData::from_settings(settings)?,
            ether: super::kh2_ether::Ether::from_settings(settings)?,
            scan: super::kh2_scan::Scale::from_settings(settings)?,
        })
    }

    /// Clip `clip` as Keyblade `item` plays it: the weapon bank's sounds
    /// come from the Keyblade's own bank.
    pub fn keyblade_clip(&self, item: Option<u16>, clip: u32) -> u32 {
        match item
            .and_then(|item| self.keyblade_sets.get(&item))
            .and_then(|set| set.bank)
        {
            Some(bank) if clip / 1000 == WEAPON_BANK => bank * 1000 + clip % 1000,
            _ => clip,
        }
    }

    /// The shapes hit window `hit` strikes with while Keyblade `item` is
    /// equipped: its own weapon shapes where it has them.
    pub fn keyblade_hit_shapes(&self, item: Option<u16>, hit: &Hit) -> &[Shape] {
        let own = item
            .and_then(|item| self.keyblade_sets.get(&item))
            .filter(|_| !hit.area)
            .zip(hit.group)
            .and_then(|(set, group)| set.shapes.get(&group));
        match own {
            Some(shapes) => shapes,
            None => self.hit_shapes(hit),
        }
    }

    /// Hit window `hit`'s reach while Keyblade `item` is equipped.
    pub fn keyblade_reach(&self, item: Option<u16>, hit: &Hit) -> f32 {
        item.and_then(|item| self.keyblade_sets.get(&item))
            .filter(|_| !hit.area)
            .zip(hit.group)
            .and_then(|(set, group)| set.reach.get(&group).copied())
            .unwrap_or(hit.reach)
    }

    /// The ability item Keyblade `item` gives (0: none).
    pub fn keyblade_ability(&self, item: Option<u16>) -> u16 {
        item.and_then(|item| self.keyblade_sets.get(&item))
            .map_or(0, |set| set.ability)
    }

    /// The shapes hit window `hit` strikes with; empty for tables without
    /// them.
    pub fn hit_shapes(&self, hit: &Hit) -> &[Shape] {
        hit.group
            .and_then(|group| self.shapes.get(&(hit.area, group)))
            .map_or(&[], Vec::as_slice)
    }

    /// The move a `defend` state plays: a defensive one or the landing.
    pub fn move_for(&self, defend: u8) -> Option<Move> {
        match defend {
            LAND => self.air.map(|air| air.land),
            RUN => self.air?.quick_run.map(|moves| moves.run),
            RUN_END => self.air?.quick_run.map(|moves| moves.end),
            _ => self.defense.and_then(|d| d.by_state(defend)),
        }
    }

    /// The air moves and values with Jack's growth abilities applied: High
    /// Jump's height and motion, Aerial Dodge's and Glide's level values.
    pub fn air_for(&self, abilities: &Abilities) -> Option<Air> {
        let mut air = self.air?;
        let Some(levels) = self.levels else {
            return Some(air);
        };
        let at = |ability: Ability| usize::from(abilities.value(ability).clamp(1, 4) - 1);
        if abilities.value(Ability::HighJump) > 0 {
            air.height = levels.high_jump[at(Ability::HighJump)];
            if let Some(high) = air.high_jump {
                air.jump = high;
            }
        }
        let dodge = at(Ability::AerialDodge);
        air.dodge_height = levels.dodge_height[dodge];
        air.dodge_speed = levels.dodge_speed[dodge];
        let glide = at(Ability::Glide);
        air.glide_speed = levels.glide_speed[glide];
        air.glide_factor = levels.glide_factor[glide];
        air.glide_offset = levels.glide_offset[glide];
        air.glide_max_descent = levels.glide_max_descent[glide];
        air.glide_inertia = levels.glide_inertia[glide];
        air.glide_min_height = levels.glide_min_height[glide];
        air.glide_end_height = levels.glide_end_height[glide];
        Some(air)
    }

    /// Quick Run's values at Jack's level, when he has it.
    pub fn quick_run_for(&self, abilities: &Abilities) -> Option<QuickRunLevel> {
        let level = abilities.value(Ability::QuickRun);
        if level == 0 {
            return None;
        }
        Some(self.levels?.quick_run?[usize::from(level.clamp(1, 4) - 1)])
    }

    /// Dodge Roll's invincibility ticks at Jack's level.
    pub fn roll_invincible_for(&self, abilities: &Abilities) -> u16 {
        let level = usize::from(abilities.value(Ability::DodgeRoll).clamp(1, 4) - 1);
        match (self.levels, self.defense) {
            (Some(levels), _) => levels.roll_invincible[level],
            (None, Some(defense)) => defense.roll_invincible,
            (None, None) => 0,
        }
    }

    /// The air move a [`Flight::motion`] plays.
    pub fn air_move(&self, motion: u8) -> Option<Move> {
        self.air?.air_move(motion)
    }

    pub fn by_attack(&self, attack: u8) -> Option<&Motion> {
        self.motions.iter().find(|motion| motion.attack == attack)
    }
}

/// `cue<k>_motion`, `_tick` and `_sound`, by motion in tick order. A cue
/// with `_voice` instead of `_sound` plays nothing.
fn cues(settings: &BTreeMap<String, i64>) -> io::Result<BTreeMap<u8, Vec<Cue>>> {
    let mut cues: BTreeMap<u8, Vec<Cue>> = BTreeMap::new();
    for k in 0.. {
        let key = |name: &str| format!("cue{k}_{name}");
        let Some(&motion) = settings.get(&key("motion")) else {
            break;
        };
        let tick = settings
            .get(&key("tick"))
            .copied()
            .ok_or_else(|| invalid(format!("kh2-combo is missing `{}`", key("tick"))))?;
        let sound = match settings.get(&key("sound")) {
            Some(&clip) => {
                u32::try_from(clip).map_err(|_| invalid("kh2-combo cue sound out of range"))?
            }
            None if settings.contains_key(&key("voice")) => continue,
            None => return Err(invalid(format!("kh2-combo cue {k} needs a sound"))),
        };
        cues.entry(motion.clamp(0, 255) as u8)
            .or_default()
            .push(Cue {
                tick: tick.clamp(0, 0xffff) as u16,
                sound,
            });
    }
    for list in cues.values_mut() {
        list.sort_by_key(|cue| cue.tick);
    }
    Ok(cues)
}

impl Air {
    /// The air move a [`Flight::motion`] plays.
    pub fn air_move(&self, motion: u8) -> Option<Move> {
        let air = *self;
        match motion {
            JUMP => Some(air.jump),
            FALL => Some(air.fall),
            DODGE => Some(air.dodge),
            GLIDE => Some(air.glide),
            HOVER => Some(air.hover),
            RECOVER => air.recover.map(|recover| recover.motion),
            _ => None,
        }
    }
}

/// Jack's live combo state; saved with the battle plugins.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct State {
    /// Index into [`Data::motions`] of the motion this state started.
    pub motion: Option<u8>,
    /// Ticks since that motion started.
    pub tick: u16,
    /// Hits in this combo, counted from 1.
    pub count: u8,
    /// Whether this swing has hit something.
    pub hit: bool,
    /// The hit window open now, as an index into the motion's hits.
    pub open_hit: Option<u8>,
    /// Whether a turn toward the target is running.
    pub turning: bool,
    /// The defensive motion running: 0 none, 1 roll, 2 guard, 3 block,
    /// 4 landing, 5 Quick Run, 6 its slow-down.
    #[serde(default)]
    pub defend: u8,
    /// Quick Run's movement while it runs.
    #[serde(default)]
    pub run: Option<Run>,
    /// Whether Square is held this frame.
    #[serde(default)]
    pub square_held: bool,
    /// An air motion is going on from its return frame.
    #[serde(default)]
    pub lap: bool,
    #[serde(default)]
    pub defend_tick: u16,
    /// A blocked hit whose block motion has not started yet.
    #[serde(default)]
    pub block_pending: bool,
    /// Finisher chains taken in the string, from 1.
    #[serde(default)]
    pub chains: u8,
    /// The field map a field jump began on.
    #[serde(default)]
    pub map: Option<u32>,
    /// Off the ground: KH2's jump curve owns Jack's height.
    #[serde(default)]
    pub flight: Option<Flight>,
    /// Jack's sound pitch picks.
    #[serde(default)]
    pub sound: SoundState,
    /// How a KH2 hit is moving this character.
    #[serde(default)]
    pub knock: Option<Knock>,
    /// What the open hit window's tests against each victim came to, for
    /// the playtest log; never saved.
    #[serde(skip)]
    pub tests: Vec<WindowTest>,
}

/// One victim's result in a hit window, for the playtest log.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowTest {
    pub victim: crate::actors::ActorId,
    pub hit: bool,
    /// A hit landed, guarded or not: the window is done with this victim.
    pub landed: bool,
    pub text: String,
}

/// The generator that picks sound pitches.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SoundState {
    /// 0 until the first pick seeds it.
    pub pitch_seed: u32,
}

impl SoundState {
    /// The next pitch pick (seeded from `now` the first time).
    pub fn pitch(&mut self, now: u64) -> u32 {
        if self.pitch_seed == 0 {
            self.pitch_seed = (now as u32) | 1;
        }
        sound_random(&mut self.pitch_seed)
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        if *self != Self::default() {
            fold(0x4b32_534e);
            fold(self.pitch_seed);
        }
    }
}

/// One KH2 jump arc and what Jack does in the air.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Flight {
    /// Height (y down) at the start of the current arc, and now.
    pub base: f32,
    pub y: f32,
    /// Ticks into the current arc (negative: still on the ground).
    pub t: f32,
    pub height: f32,
    pub period: f32,
    /// The last floor height seen under Jack (y down).
    pub ground: f32,
    /// Whether the arc's rise was already cut short.
    pub cut: bool,
    /// Horizontal velocity per tick (x, z).
    pub velocity: [f32; 2],
    /// The stick this frame (x, z), at most length 1.
    pub stick: [f32; 2],
    pub jump_held: bool,
    pub glide_held: bool,
    /// Whether Aerial Dodge is still unused this airtime.
    pub dodge_ready: bool,
    /// The air move playing ([`JUMP`] .. [`HOVER`]; 0 none or an attack).
    pub motion: u8,
    pub motion_tick: u16,
    /// Ticks since the arc's launch, for the rules that step once a frame.
    pub frame: u8,
    /// The glide's descent per tick, set once a frame.
    pub descent: f32,
    /// A held stretch of a ground motion lifts Jack: the motion's own travel
    /// moves him, not the arc. `carry` is its last tick's move (x, y, z).
    pub carried: bool,
    pub carry: [f32; 3],
    /// The floor gave way under a ground move: its fall motion blends in
    /// over 16 frames.
    #[serde(default)]
    pub dropped: bool,
}

/// Quick Run's movement: a velocity that slows by a share each frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Run {
    /// Horizontal velocity per tick (x, z).
    pub velocity: [f32; 2],
    pub damping: f32,
    pub release: f32,
    /// Ticks the hold may still last; 0 once Square is let go.
    pub hold: f32,
    pub frame: u8,
}

impl Run {
    /// A run along `direction` (x, z, unit length) at `level`'s values.
    pub fn start(direction: [f32; 2], level: QuickRunLevel) -> Self {
        Self {
            velocity: [direction[0] * level.speed, direction[1] * level.speed],
            damping: level.damping,
            release: level.release,
            hold: level.hold,
            frame: 0,
        }
    }

    /// One tick: the hold runs down while Square is held and ends when it
    /// is let go; the speed slows once a frame. Returns whether the hold
    /// ended on this tick.
    pub fn tick(&mut self, held: bool) -> bool {
        let mut ended = false;
        if self.hold > 0.0 {
            self.hold = if held { self.hold - 1.0 } else { 0.0 };
            if self.hold <= 0.0 {
                self.hold = 0.0;
                self.damping = self.release;
                ended = true;
            }
        }
        if self.frame % FRAME_TICKS == 0 {
            self.velocity = [
                self.velocity[0] * self.damping,
                self.velocity[1] * self.damping,
            ];
        }
        self.frame = self.frame.wrapping_add(1);
        ended
    }
}

/// Ticks per frame of the combat rules. Velocity rules that run once a
/// frame, without the frame's time step, change on every second tick.
pub const FRAME_TICKS: u8 = 2;

pub const JUMP: u8 = 1;
pub const FALL: u8 = 2;
pub const DODGE: u8 = 3;
pub const GLIDE: u8 = 4;
pub const HOVER: u8 = 5;
/// Aerial Recovery's jump out of a blow.
pub const RECOVER: u8 = 6;

impl Flight {
    /// A new arc from height `y`: up `height`, then down.
    pub fn launch(&mut self, y: f32, height: f32, gravity: f32) {
        self.base = y;
        self.y = y;
        self.t = 0.0;
        self.height = height.max(0.0);
        self.period = if gravity > 0.0 {
            (2.0 * self.height / gravity).sqrt()
        } else {
            0.0
        };
        self.cut = false;
        self.frame = 0;
    }

    /// A flight a held motion carries from height `y`.
    pub fn carried(y: f32) -> Self {
        Self {
            base: y,
            y,
            ground: y,
            t: 1.0,
            dodge_ready: true,
            carried: true,
            ..Self::default()
        }
    }

    /// The carried flight lets go: a fall from where Jack is, keeping the
    /// motion's last move as velocity, at most `ledge_speed` per tick.
    pub fn release(&mut self, gravity: f32, ledge_speed: f32) {
        let [x, y, z] = self.carry;
        let speed = (x * x + y * y + z * z).sqrt();
        let k = if speed > ledge_speed && speed > 0.0 {
            ledge_speed / speed
        } else {
            1.0
        };
        self.launch(self.y, 0.0, gravity);
        self.velocity = [x * k, z * k];
        self.carried = false;
        self.carry = [0.0; 3];
        self.dropped = true;
    }

    /// Whether this tick starts a frame of the once-a-frame rules.
    pub fn frame_start(&self) -> bool {
        self.frame % FRAME_TICKS == 0
    }

    /// Air steering, once a frame: toward `target` (per tick) with the
    /// stick, else slowing down.
    pub fn steer(&mut self, target: Option<[f32; 2]>) {
        if !self.frame_start() {
            return;
        }
        let v = self.velocity;
        self.velocity = match target {
            Some(t) => [v[0] * 0.9 + t[0] * 0.1, v[1] * 0.9 + t[1] * 0.1],
            None => [v[0] * 0.95, v[1] * 0.95],
        };
    }

    /// The glide's velocity along `yaw` and its descent from `height` above
    /// the floor, once a frame; a hover only slows down.
    pub fn glide(&mut self, air: &Air, gliding: bool, yaw: f32, height: f32) {
        if !self.frame_start() {
            return;
        }
        if gliding {
            let v = self.velocity;
            let speed = air.glide_speed * (1.0 - air.glide_inertia)
                + (v[0] * v[0] + v[1] * v[1]).sqrt() * air.glide_inertia;
            self.velocity = [yaw.sin() * speed, yaw.cos() * speed];
        } else {
            self.velocity = [self.velocity[0] * 0.9, self.velocity[1] * 0.9];
        }
        self.descent =
            ((height - air.glide_offset).max(0.0) * air.glide_factor).min(air.glide_max_descent);
    }

    /// The arc's height `t` ticks in: an eased rise for `period` ticks, then a
    /// gravity fall.
    pub fn curve(&self, t: f32, gravity: f32) -> f32 {
        use std::f32::consts::FRAC_PI_2;
        if t < self.period && self.period > 0.0 {
            let eased = ((t / self.period) * FRAC_PI_2).sin() * FRAC_PI_2;
            self.base - self.height * eased.sin()
        } else {
            let fall = t - self.period;
            self.base - self.height + gravity * fall * fall / 2.0
        }
    }

    /// One tick of the arc; the fall never goes faster than `max_fall`.
    pub fn step(&mut self, gravity: f32, max_fall: f32) -> f32 {
        self.t += 1.0;
        if self.t <= 0.0 {
            return self.y;
        }
        let target = self.curve(self.t, gravity);
        self.y += (target - self.y).min(max_fall);
        self.y
    }

    /// Past the top of the arc.
    pub fn descending(&self) -> bool {
        self.t >= self.period
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.base,
            self.ground,
            self.y,
            self.t,
            self.height,
            self.period,
            self.velocity[0],
            self.velocity[1],
            self.stick[0],
            self.stick[1],
        ] {
            fold(value.to_bits());
        }
        fold(
            u32::from(self.cut)
                | u32::from(self.jump_held) << 1
                | u32::from(self.glide_held) << 2
                | u32::from(self.dodge_ready) << 3,
        );
        fold(u32::from(self.motion) | u32::from(self.motion_tick) << 8);
        if self.frame != 0 || self.descent != 0.0 || self.carried {
            fold(u32::from(self.frame) | u32::from(self.carried) << 8);
            for value in [self.descent, self.carry[0], self.carry[1], self.carry[2]] {
                fold(value.to_bits());
            }
        }
    }
}

/// The state holds EE values only (no NaN), so equality is total.
impl Eq for State {}
impl Eq for Flight {}

pub const ROLL: u8 = 1;
pub const GUARD: u8 = 2;
pub const BLOCK: u8 = 3;
/// The landing motion after a jump, cancellable like a defensive move.
pub const LAND: u8 = 4;
/// Quick Run's dash, then its slow-down.
pub const RUN: u8 = 5;
pub const RUN_END: u8 = 6;

impl Defense {
    pub fn by_state(&self, defend: u8) -> Option<Move> {
        match defend {
            ROLL => Some(self.roll),
            GUARD => Some(self.guard),
            BLOCK => Some(self.success),
            _ => None,
        }
    }
}

impl State {
    /// Nothing running, but still in the air if Jack was.
    /// Whether Quick Run floats now: through its dash and the slow-down
    /// before `float_end`. A floating run keeps its height over drops.
    pub fn run_floating(&self, float_end: u16) -> bool {
        self.run.is_some()
            && (self.defend == RUN || (self.defend == RUN_END && self.defend_tick < float_end))
    }

    pub fn cleared(&self) -> State {
        State {
            flight: self.flight.clone(),
            sound: self.sound,
            knock: self.knock.clone(),
            square_held: self.square_held,
            ..State::default()
        }
    }

    /// Whether a motion, move or jump still holds Jack.
    pub fn busy(&self) -> bool {
        self.motion.is_some()
            || self.defend != 0
            || self.block_pending
            || self.run.is_some()
            || self.flight.is_some()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.motion.map_or(0xff, u32::from));
        fold(u32::from(self.tick));
        fold(u32::from(self.count));
        fold(u32::from(self.hit));
        fold(self.open_hit.map_or(0xff, u32::from));
        fold(u32::from(self.turning));
        fold(u32::from(self.defend));
        fold(u32::from(self.defend_tick));
        fold(u32::from(self.block_pending));
        if let Some(run) = &self.run {
            fold(0x5255_4e00);
            for value in [
                run.velocity[0],
                run.velocity[1],
                run.damping,
                run.release,
                run.hold,
            ] {
                fold(value.to_bits());
            }
            fold(u32::from(run.frame));
        }
        if self.chains != 0 {
            fold(0x4b32_4650);
            fold(u32::from(self.chains));
        }
        if let Some(flight) = &self.flight {
            flight.fold_digest(fold);
        }
        self.sound.fold_digest(fold);
        if let Some(knock) = &self.knock {
            knock.fold_digest(fold);
        }
    }
}

/// Where an enemy is, seen from the attacker.
#[derive(Debug, Clone, Copy)]
pub struct Seen {
    pub distance: f32,
    /// Cosine between the aim direction and the direction to the enemy.
    pub cos: f32,
    /// The enemy's height relative to Jack (y down: negative is above).
    pub dy: f32,
    pub is_target: bool,
}

/// Where a string stands as a press picks its row: its steps after the
/// press was let in, whether a finisher-chain window is open, the hit
/// limit for the ground or the air, and whether Berserk Charge holds the
/// finisher off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub count: u8,
    pub chains: u8,
    pub in_chain: bool,
    pub limit: u8,
    pub endless: bool,
}

impl Standing {
    /// Whether a row counting `offset` hits past the count finishes the
    /// string: never while Berserk Charge holds it off, always inside a
    /// finisher-chain window, else once the count reaches the limit.
    pub fn finishes(&self, offset: i8) -> bool {
        if self.endless {
            return false;
        }
        if self.in_chain {
            return true;
        }
        i16::from(self.count) + i16::from(offset) >= i16::from(self.limit)
    }
}

/// The KH2 attack-table walk: the index of the motion to play next.
pub fn choose(
    data: &Data,
    playing: Option<u8>,
    standing: &Standing,
    enemies: &[Seen],
    airborne: bool,
    abilities: &Abilities,
) -> Option<usize> {
    let passes = |motion: &Motion| {
        if !row_allowed(motion, standing, airborne, abilities)
            || motion.special.is_some()
            || motion.limit
        {
            return false;
        }
        let within = |seen: &Seen| {
            seen.distance >= motion.near
                && seen.distance < motion.far
                && seen.cos > motion.cos_min
                && seen.cos <= motion.cos_max
                && motion
                    .dy
                    .is_none_or(|(bottom, top)| seen.dy > bottom && seen.dy <= top)
        };
        match motion.kind {
            1 => enemies.iter().any(|seen| seen.is_target && within(seen)),
            2 => enemies.iter().any(within),
            3 => true,
            _ => false,
        }
    };
    let mut blocked = None;
    for (index, motion) in data.motions.iter().enumerate() {
        if !passes(motion) {
            continue;
        }
        if playing != Some(index as u8) {
            return Some(index);
        }
        blocked.get_or_insert(index);
    }
    if let Some(index) = blocked {
        let fallback = data.motions[index].fallback;
        if let Some(found) = data
            .motions
            .iter()
            .position(|motion| motion.id == fallback && !motion.limit)
        {
            return Some(found);
        }
    }
    data.motions.iter().position(|motion| {
        motion.kind == 3
            && !motion.finisher
            && motion.air_row == airborne
            && motion.ability.is_none()
            && motion.special.is_none()
            && !motion.limit
    })
}

/// The row gate: its ability is on, it is for the ground or the air as Jack
/// is, a finisher only when the string finishes at its offset, and any
/// other row unless the string finishes and has taken a finisher chain.
pub fn row_allowed(
    motion: &Motion,
    standing: &Standing,
    airborne: bool,
    abilities: &Abilities,
) -> bool {
    if motion.air_row != airborne
        || motion
            .ability
            .is_some_and(|ability| abilities.value(ability) == 0)
    {
        return false;
    }
    if motion.finisher {
        standing.finishes(motion.cof)
    } else {
        !(standing.finishes(0) && standing.chains >= 2)
    }
}

/// The row a special press starts, by its table id.
pub fn special(data: &Data, id: u8) -> Option<usize> {
    data.motions
        .iter()
        .position(|motion| motion.special == Some(id))
}

/// Whether the jump's height holds at `tick` of the motion.
pub fn holding(motion: &Motion, tick: u16) -> bool {
    motion
        .holds
        .iter()
        .any(|(start, end)| tick >= *start && tick < *end)
}

/// The hit window open at `tick`, if any.
pub fn open_hit(motion: &Motion, tick: u16) -> Option<usize> {
    motion
        .hits
        .iter()
        .position(|hit| tick >= hit.start && tick < hit.end)
}

/// The turn window running at `tick`, if any.
pub fn turn_at(motion: &Motion, tick: u16) -> Option<&Turn> {
    motion
        .turns
        .iter()
        .find(|turn| tick >= turn.start && tick < turn.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_run_floats_through_its_dash_and_the_slow_downs_start() {
        let mut state = State {
            defend: RUN,
            run: Some(Run::default()),
            ..State::default()
        };
        assert!(state.run_floating(28));
        state.defend = RUN_END;
        state.defend_tick = 27;
        assert!(state.run_floating(28));
        state.defend_tick = 28;
        assert!(!state.run_floating(28));
        state.run = None;
        state.defend = RUN;
        assert!(!state.run_floating(28));
    }

    #[test]
    fn quick_run_slows_each_frame_and_its_hold_ends_on_release() {
        let mut run = Run {
            velocity: [10.0, 0.0],
            damping: 0.5,
            release: 0.25,
            hold: 3.0,
            frame: 0,
        };
        assert!(!run.tick(true));
        assert_eq!(run.velocity, [5.0, 0.0]);
        assert!(!run.tick(true));
        assert_eq!(run.velocity, [5.0, 0.0]);
        // The hold runs out on the third held tick; the slower share takes
        // over at once.
        assert!(run.tick(true));
        assert_eq!(run.velocity, [1.25, 0.0]);
        let mut early = Run {
            velocity: [8.0, 0.0],
            damping: 1.0,
            release: 0.5,
            hold: 30.0,
            frame: 1,
        };
        assert!(early.tick(false));
        assert_eq!(early.hold, 0.0);
        assert_eq!(early.velocity, [8.0, 0.0]);
        assert!(!early.tick(false));
        assert_eq!(early.velocity, [4.0, 0.0]);
    }

    fn motion(id: i16, fallback: i16, kind: u8, finisher: bool, attack: u8) -> Motion {
        Motion {
            name: format!("{id}"),
            id,
            fallback,
            kind,
            finisher,
            attack,
            length: 48,
            combo: Some((23, 48)),
            chain: None,
            hits: Vec::new(),
            turns: Vec::new(),
            near: if kind == 1 { 166.0 } else { 0.0 },
            far: if kind == 1 { 277.0 } else { 166.0 },
            cos_min: if kind == 1 { 0.99996 } else { -0.707 },
            cos_max: if kind == 1 { 1.0 } else { 0.924 },
            dy: None,
            air: None,
            slot: super::super::action::attack_motion(attack),
            ability: None,
            special: None,
            limit: false,
            cof: 0,
            air_row: false,
            holds: Vec::new(),
        }
    }

    /// Table order: side finisher, finisher, lunge, side swing, first swing.
    fn data() -> Data {
        Data {
            motions: vec![
                motion(2, -1, 2, true, 4),
                motion(3, 2, 3, true, 2),
                motion(6, -1, 1, false, 1),
                motion(4, -1, 2, false, 3),
                motion(5, 6, 3, false, 0),
            ],
            limit: 3,
            defense: None,
            air: None,
            levels: None,
            support: None,
            cues: BTreeMap::new(),
            trail: None,
            casters: None,
            shapes: BTreeMap::new(),
            knock: None,
            keyblade: None,
            keyblade_sets: BTreeMap::new(),
            magic: None,
            limit_attack: None,
            ether: None,
            scan: None,
        }
    }

    #[test]
    fn one_close_enemy_plays_two_swings_then_the_finisher() {
        let data = data();
        let close = [Seen {
            distance: 50.0,
            cos: 1.0,
            dy: 0.0,
            is_target: true,
        }];
        let first = choose(
            &data,
            None,
            &standing(1, 3),
            &close,
            false,
            &Abilities::default(),
        )
        .unwrap();
        assert_eq!(data.motions[first].attack, 0);
        let second = choose(
            &data,
            Some(first as u8),
            &standing(2, 3),
            &close,
            false,
            &Abilities::default(),
        )
        .unwrap();
        assert_eq!(data.motions[second].attack, 1);
        let third = choose(
            &data,
            Some(second as u8),
            &standing(3, 3),
            &close,
            false,
            &Abilities::default(),
        )
        .unwrap();
        assert_eq!(data.motions[third].attack, 2);
    }

    #[test]
    fn a_distant_target_opens_with_the_lunge_and_a_side_enemy_takes_the_side_swing() {
        let data = data();
        let far = [Seen {
            distance: 200.0,
            cos: 1.0,
            dy: 0.0,
            is_target: true,
        }];
        assert_eq!(
            data.motions[choose(
                &data,
                None,
                &standing(1, 3),
                &far,
                false,
                &Abilities::default()
            )
            .unwrap()]
            .attack,
            1
        );
        let side = [
            Seen {
                distance: 50.0,
                cos: 1.0,
                dy: 0.0,
                is_target: true,
            },
            Seen {
                distance: 80.0,
                cos: 0.2,
                dy: 0.0,
                is_target: false,
            },
        ];
        assert_eq!(
            data.motions[choose(
                &data,
                None,
                &standing(1, 3),
                &side,
                false,
                &Abilities::default()
            )
            .unwrap()]
            .attack,
            3
        );
        assert_eq!(
            data.motions[choose(
                &data,
                None,
                &standing(3, 3),
                &side,
                false,
                &Abilities::default()
            )
            .unwrap()]
            .attack,
            4
        );
    }

    /// A string at count `count` against limit `limit`, no chain taken.
    fn standing(count: u8, limit: u8) -> Standing {
        Standing {
            count,
            chains: 1,
            in_chain: false,
            limit,
            endless: false,
        }
    }

    #[test]
    fn a_string_finishes_at_its_limit_in_a_chain_window_and_never_under_berserk() {
        let at = standing(2, 3);
        assert!(!at.finishes(0));
        assert!(at.finishes(1), "a row counting one more");
        assert!(standing(3, 3).finishes(0));
        let chain = Standing {
            in_chain: true,
            ..standing(1, 3)
        };
        assert!(chain.finishes(0));
        let berserk = Standing {
            endless: true,
            ..chain
        };
        assert!(!berserk.finishes(5));
    }

    #[test]
    fn other_rows_stop_at_the_limit_only_once_a_finisher_chain_was_taken() {
        let data = data();
        let first = &data.motions[4];
        let kit = Abilities::default();
        assert!(row_allowed(first, &standing(3, 3), false, &kit));
        let chained = Standing {
            chains: 2,
            ..standing(3, 3)
        };
        assert!(!row_allowed(first, &chained, false, &kit));
        assert!(row_allowed(
            first,
            &Standing {
                chains: 2,
                ..standing(2, 3)
            },
            false,
            &kit
        ));
        // A finisher-chain window finishes the string at any count.
        let window = Standing {
            in_chain: true,
            chains: 2,
            ..standing(1, 3)
        };
        assert!(!row_allowed(first, &window, false, &kit));
        assert!(row_allowed(&data.motions[1], &window, false, &kit));
    }

    #[test]
    fn the_jump_arc_rises_to_its_height_then_falls_no_faster_than_the_cap() {
        let gravity = 0.408_163_25;
        let mut flight = Flight::default();
        flight.launch(0.0, 185.0, gravity);
        assert!((flight.period - 30.11).abs() < 0.05);
        let mut lowest: f32 = 0.0;
        let mut previous = 0.0;
        for _ in 0..200 {
            let y = flight.step(gravity, 16.0);
            lowest = lowest.min(y);
            assert!(y - previous <= 16.0 + 1e-3);
            previous = y;
        }
        assert!((lowest + 185.0).abs() < 0.5, "apex {lowest}");
        assert!(previous > 1000.0);
    }

    #[test]
    fn air_velocity_rules_step_once_every_frame_of_two_ticks() {
        let mut flight = Flight::default();
        flight.launch(0.0, 185.0, 0.408_163_25);
        for _ in 0..2 {
            flight.steer(Some([10.0, 0.0]));
            flight.frame = flight.frame.wrapping_add(1);
        }
        assert!((flight.velocity[0] - 1.0).abs() < 1e-6);
        for _ in 0..2 {
            flight.steer(None);
            flight.frame = flight.frame.wrapping_add(1);
        }
        assert!((flight.velocity[0] - 0.95).abs() < 1e-6);
        // A new launch starts a frame on its own tick.
        flight.frame = 1;
        flight.launch(0.0, 10.0, 0.408_163_25);
        assert!(flight.frame_start());
    }

    #[test]
    fn a_lift_lets_go_into_a_fall_keeping_its_last_move_up_to_the_cap() {
        let gravity = 0.408_163_25;
        let mut flight = Flight::carried(-100.0);
        assert!(flight.carried && flight.descending());
        flight.y = -138.0;
        flight.carry = [3.0, -4.0, 0.0];
        flight.release(gravity, 2.5);
        assert!(!flight.carried);
        assert_eq!(flight.velocity, [1.5, 0.0]);
        assert_eq!(
            (flight.base, flight.height, flight.period),
            (-138.0, 0.0, 0.0)
        );
        let y = flight.step(gravity, 16.0);
        assert!(y > -138.0, "falls at once, {y}");
        // A slow last move is kept as it is.
        let mut slow = Flight::carried(0.0);
        slow.carry = [0.5, 0.0, 1.0];
        slow.release(gravity, 7.4);
        assert_eq!(slow.velocity, [0.5, 1.0]);
    }

    #[test]
    fn air_rows_answer_only_in_the_air() {
        let mut data = data();
        let mut air = motion(9, -1, 3, false, 6);
        air.air_row = true;
        air.air = Some(AirLaunch {
            launch: 21.0,
            max: 71.0,
            min: 21.0,
            speed: (-8.0, 8.0),
            adjust: 85.0,
            raise: false,
        });
        data.motions.push(air);
        let close = [Seen {
            distance: 50.0,
            cos: 1.0,
            dy: 0.0,
            is_target: true,
        }];
        let ground = choose(
            &data,
            None,
            &standing(1, 3),
            &close,
            false,
            &Abilities::default(),
        )
        .unwrap();
        assert_eq!(data.motions[ground].attack, 0);
        let up = choose(
            &data,
            None,
            &standing(1, 3),
            &close,
            true,
            &Abilities::default(),
        )
        .unwrap();
        assert_eq!(data.motions[up].attack, 6);
    }

    #[test]
    fn ability_rows_wait_for_their_ability_and_finishers_count_their_offset() {
        let mut data = data();
        let mut leap = motion(37, -1, 0, true, 0);
        leap.special = Some(37);
        leap.cof = 1;
        leap.ability = Some(Ability::FinishingLeap);
        data.motions.push(leap);
        let leap = &data.motions[5];
        let mut kit = Abilities::default();
        assert!(
            !row_allowed(leap, &standing(2, 3), false, &kit),
            "not equipped"
        );
        kit.set(Ability::FinishingLeap, 1, u16::MAX);
        assert!(
            row_allowed(leap, &standing(2, 3), false, &kit),
            "the hit before the finisher"
        );
        assert!(!row_allowed(leap, &standing(1, 3), false, &kit));
        assert_eq!(special(&data, 37), Some(5));
        let close = [Seen {
            distance: 50.0,
            cos: 1.0,
            dy: 0.0,
            is_target: true,
        }];
        let third = choose(&data, Some(1), &standing(3, 3), &close, false, &kit).unwrap();
        assert_ne!(data.motions[third].special, Some(37), "never by the walk");
    }

    #[test]
    fn cues_and_hit_sounds_read_from_the_table_and_leftover_voices_play_nothing() {
        let mut settings: BTreeMap<String, i64> = [
            ("motions", 1),
            ("limit", 3),
            ("m0_id", 5),
            ("m0_fallback", -1),
            ("m0_kind", 3),
            ("m0_finisher", 0),
            ("m0_attack", 0),
            ("m0_length", 40),
            ("m0_hit0_start", 4),
            ("m0_hit0_end", 9),
            ("m0_hit0_power", 100),
            ("m0_hit0_react", 3),
            ("m0_hit0_reach", 80),
            ("m0_hit0_sound", 500_003),
            ("cue0_motion", 25),
            ("cue0_tick", 1),
            ("cue0_sound", 500_035),
            ("cue1_motion", 25),
            ("cue1_tick", 0),
            ("cue1_voice", 4),
            ("voice4_priority", 1),
            ("voice4_e0_line", 9),
            ("voice4_e0_weight", 0),
            ("voice_line9_ticks", 30),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let data = Data::from_settings(&settings).unwrap();
        assert_eq!(data.motions[0].hits[0].sound, Some(500_003));
        assert_eq!(
            data.cues[&25],
            vec![Cue {
                tick: 1,
                sound: 500_035
            }]
        );
        settings.remove("cue0_sound");
        assert!(Data::from_settings(&settings).is_err());
    }

    #[test]
    fn hit_sparks_read_from_the_table() {
        let mut settings: BTreeMap<String, i64> = [
            ("motions", 1),
            ("limit", 3),
            ("m0_id", 5),
            ("m0_fallback", -1),
            ("m0_kind", 3),
            ("m0_finisher", 0),
            ("m0_attack", 0),
            ("m0_length", 40),
            ("m0_hit0_start", 4),
            ("m0_hit0_end", 9),
            ("m0_hit0_power", 100),
            ("m0_hit0_react", 3),
            ("m0_hit0_reach", 80),
            ("m0_hit1_start", 10),
            ("m0_hit1_end", 12),
            ("m0_hit1_power", 100),
            ("m0_hit1_react", 3),
            ("m0_hit1_reach", 80),
            ("m0_hit1_spark", 2),
            ("m0_hit1_spread", 3),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let data = Data::from_settings(&settings).unwrap();
        let hits = &data.motions[0].hits;
        assert_eq!((hits[0].spark, hits[0].spread), (0, 0));
        assert_eq!((hits[1].spark, hits[1].spread), (2, 3));
        // A spark alone keeps the effect table for the hits.
        assert!(data.casters.is_some());
        settings.remove("m0_hit1_spark");
        assert!(Data::from_settings(&settings).unwrap().casters.is_none());
    }

    #[test]
    fn hit_shapes_follow_their_group() {
        let mut settings: BTreeMap<String, i64> = [
            ("motions", 1),
            ("limit", 3),
            ("m0_id", 5),
            ("m0_fallback", -1),
            ("m0_kind", 3),
            ("m0_finisher", 0),
            ("m0_attack", 0),
            ("m0_length", 40),
            ("m0_hit0_start", 4),
            ("m0_hit0_end", 9),
            ("m0_hit0_power", 100),
            ("m0_hit0_react", 3),
            ("m0_hit0_reach", 100),
            ("m0_hit0_group", 1),
            ("shape_w1_count", 1),
            ("shape_w1_0_kind", 3),
            ("shape_w1_0_bone", 2),
            ("shape_w1_0_x", -31_350),
            ("shape_w1_0_y", 0),
            ("shape_w1_0_z", 0),
            ("shape_w1_0_dy", 0),
            ("shape_w1_0_radius", 36_880),
            ("shape_w1_0_height", 36_880),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let data = Data::from_settings(&settings).unwrap();
        let shapes = data.hit_shapes(&data.motions[0].hits[0]);
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].offset[0], -31.35);
        assert_eq!(shapes[0].radius, 36.88);
        // An area window reads the body's group of the same number.
        settings.insert("m0_hit0_area".into(), 1);
        let data = Data::from_settings(&settings).unwrap();
        assert!(data.hit_shapes(&data.motions[0].hits[0]).is_empty());
    }

    #[test]
    fn a_keyblade_strikes_sounds_and_gives_its_own() {
        let mut settings: BTreeMap<String, i64> = [
            ("motions", 1),
            ("limit", 3),
            ("m0_id", 5),
            ("m0_fallback", -1),
            ("m0_kind", 3),
            ("m0_finisher", 0),
            ("m0_attack", 0),
            ("m0_length", 40),
            ("m0_hit0_start", 4),
            ("m0_hit0_end", 9),
            ("m0_hit0_power", 100),
            ("m0_hit0_react", 3),
            ("m0_hit0_reach", 100),
            ("m0_hit0_group", 1),
            ("shape_w1_count", 1),
            ("shape_w1_0_kind", 3),
            ("shape_w1_0_bone", 2),
            ("shape_w1_0_x", -31_350),
            ("shape_w1_0_y", 0),
            ("shape_w1_0_z", 0),
            ("shape_w1_0_dy", 0),
            ("shape_w1_0_radius", 36_880),
            ("shape_w1_0_height", 36_880),
            ("keyblade33_bank", 500),
            ("keyblade34_bank", 501),
            ("keyblade34_ability", 398),
            ("keyblade35_ability", 162),
            ("keyblade34_reach_w1", 120),
            ("keyblade34_shape_w1_count", 1),
            ("keyblade34_shape_w1_0_kind", 3),
            ("keyblade34_shape_w1_0_bone", 2),
            ("keyblade34_shape_w1_0_x", -40_000),
            ("keyblade34_shape_w1_0_y", 0),
            ("keyblade34_shape_w1_0_z", 0),
            ("keyblade34_shape_w1_0_dy", 0),
            ("keyblade34_shape_w1_0_radius", 40_000),
            ("keyblade34_shape_w1_0_height", 40_000),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        settings.extend(keyblade_settings());
        let data = Data::from_settings(&settings).unwrap();
        let hit = data.motions[0].hits[0];
        // The weapon bank plays from the Keyblade's own; other banks stay.
        assert_eq!(data.keyblade_clip(Some(34), 500_035), 501_035);
        assert_eq!(data.keyblade_clip(Some(33), 500_035), 500_035);
        assert_eq!(data.keyblade_clip(Some(34), 999_003), 999_003);
        assert_eq!(data.keyblade_clip(None, 500_035), 500_035);
        // Its own shapes and reach for the group it lists, else the default.
        assert_eq!(data.keyblade_hit_shapes(Some(34), &hit)[0].offset[0], -40.0);
        assert_eq!(
            data.keyblade_hit_shapes(Some(35), &hit)[0].offset[0],
            -31.35
        );
        assert_eq!(data.keyblade_reach(Some(34), &hit), 120.0);
        assert_eq!(data.keyblade_reach(Some(33), &hit), 100.0);
        let area = Hit { area: true, ..hit };
        assert!(data.keyblade_hit_shapes(Some(34), &area).is_empty());
        assert_eq!(data.keyblade_reach(Some(34), &area), 100.0);
        assert_eq!(data.keyblade_ability(Some(35)), 162);
        assert_eq!(data.keyblade_ability(Some(33)), 0);
        assert_eq!(data.keyblade_ability(None), 0);
        // The class keys are no Keyblade's.
        assert_eq!(
            data.keyblade_sets.keys().copied().collect::<Vec<_>>(),
            [33, 34, 35]
        );
    }

    #[test]
    fn shape_pairs_touch_by_kind() {
        let sphere = |x: f32, r: f32| Placed::sphere([x, 0.0, 0.0], r);
        // Spheres: the summed radii, exclusive.
        assert!(touches(&sphere(0.0, 10.0), &sphere(19.9, 10.0)));
        assert!(!touches(&sphere(0.0, 10.0), &sphere(20.0, 10.0)));
        // An ellipsoid wide and flat: far across, short up and down.
        let ellipsoid = |centre: [f32; 3]| Placed {
            kind: 0,
            radius: 350.0,
            height: 180.0,
            centre,
        };
        let target = Placed::sphere([0.0, 0.0, 0.0], 50.0);
        assert!(touches(&target, &ellipsoid([390.0, 0.0, 0.0])));
        assert!(!touches(&target, &ellipsoid([0.0, 240.0, 0.0])));
        assert!(touches(&target, &ellipsoid([0.0, 220.0, 0.0])));
        // A column: its own height, then the ellipsoid's cross section.
        let column = Placed {
            kind: 1,
            radius: 20.0,
            height: 50.0,
            centre: [0.0, 0.0, 0.0],
        };
        assert!(touches(&column, &sphere(29.0, 10.0)));
        assert!(!touches(&column, &Placed::sphere([0.0, 61.0, 0.0], 10.0)));
        assert!(touches(&column, &Placed::sphere([0.0, 59.0, 0.0], 10.0)));
        // A point (a box's nearest point) stands as a sphere of radius 0.
        assert!(touches(&sphere(0.0, 0.0), &sphere(9.9, 10.0)));
    }

    fn knock_rules() -> KnockRules {
        KnockRules {
            slide_speed: 0.1,
            slide_keep: 0.9,
            slide_stop: 1.0,
            blow_keep: 0.8,
            blow_least: 0.1,
            blow_rise_keep: 0.8,
            gravity: 0.408_163_25,
            jump_max_fall: Some(16.0),
        }
    }

    #[test]
    fn a_jump_rises_to_its_height_and_slows_across() {
        let rules = knock_rules();
        let mut knock = Knock::jump(&rules, 20.0, [2.0, 0.0], 0.95);
        let (mut y, mut top, mut x) = (0.0f32, 0.0f32, 0.0f32);
        let mut last = 0.0;
        for _ in 0..40 {
            let Some(step) = knock.next(&rules, true) else {
                break;
            };
            y += step[1];
            top = top.min(y);
            x += step[0];
            last = step[0];
        }
        assert!((top + 20.0).abs() < 0.01, "{top}");
        assert!(last < 2.0 * 0.95f32.powi(30) && x > 0.0);
        // Landed, it is over.
        assert_eq!(knock.next(&rules, false), None);
    }

    #[test]
    fn a_jump_falls_no_faster_than_its_cap() {
        let rules = KnockRules {
            jump_max_fall: Some(1.0),
            ..knock_rules()
        };
        let mut knock = Knock::jump(&rules, 0.0, [1.0, 0.0], 0.95);
        let mut y = 0.0f32;
        let mut x = 0.0f32;
        for tick in 1..=10 {
            let step = knock.next(&rules, true).unwrap();
            // Each tick moves toward the curve, at most the cap.
            let target = jump_curve(0.0, 0.0, tick as f32, rules.gravity);
            assert!((step[1] - (target - y).min(1.0)).abs() < 1e-5, "{tick}");
            y += step[1];
            x += step[0];
            assert!((step[0] - 0.95f32.powi(tick)).abs() < 1e-6);
        }
        // Two ticks under the cap, then capped.
        assert!((y - (0.408_163_25 * 2.0 + 8.0)).abs() < 1e-4, "{y}");
        assert!(x > 0.0);
        // Rising is never capped.
        let mut rise = Knock::jump(&rules, 20.0, [0.0; 2], 0.95);
        assert!(rise.next(&rules, true).unwrap()[1] < -1.0);
    }

    #[test]
    fn knock_slide_steps_by_frame() {
        let rules = knock_rules();
        let mut knock = Knock::slide(&rules, [0.0, 1.0], 125.0).unwrap();
        let mut moved = 0.0;
        let mut ticks = 0;
        while let Some(step) = knock.next(&rules, false) {
            assert_eq!(step[1], 0.0);
            moved += step[2];
            ticks += 1;
        }
        // 12.5 per tick for a frame, then 0.81 of it each frame, until under 1.
        assert_eq!(ticks, 24);
        assert!((moved - 121.08).abs() < 0.05, "{moved}");
        // A negative distance slides toward the attacker.
        let mut pull = Knock::slide(&rules, [0.0, 1.0], -10.0).unwrap();
        assert!(pull.next(&rules, false).unwrap()[2] < 0.0);
    }

    #[test]
    fn knock_blow_rises_and_lands() {
        let rules = knock_rules();
        // Straight up: nothing across, the rise slowing each frame.
        let mut knock = Knock::blow(&rules, [1.0, 0.0], 20.0, 0.0);
        let first = knock.next(&rules, false).unwrap();
        assert_eq!(first[0], 0.0);
        assert!((first[1] - (-20.0 * 0.8 + 0.408_163_25)).abs() < 1e-5);
        assert_eq!(knock.next(&rules, true).unwrap()[1], first[1]);
        let mut height = -2.0 * first[1];
        while let Some(step) = knock.next(&rules, true) {
            height -= step[1];
            if step[1] >= 0.0 {
                break;
            }
        }
        assert!(height > 100.0 && height < 130.0, "{height}");
        // Back on the ground it is over.
        assert!(knock.next(&rules, false).is_none());
        // Out along the direction, never slower than a tenth of the start.
        let mut out = Knock::blow(&rules, [1.0, 0.0], 3.0, 45.0);
        for _ in 0..40 {
            if let Some(step) = out.next(&rules, true) {
                assert!(step[0] >= 4.5 - 1e-4);
            }
        }
    }

    #[test]
    fn reactions_pick_their_knock() {
        assert_eq!(KnockRules::mode(3), KnockMode::Flinch);
        assert_eq!(KnockRules::mode(7), KnockMode::Blow);
        assert_eq!(KnockRules::mode(11), KnockMode::Blow);
        assert_eq!(KnockRules::mode(1), KnockMode::Slide);
        assert_eq!(KnockRules::mode(2), KnockMode::Still);
    }

    fn knock_hit(react: u8) -> Hit {
        Hit {
            start: 19,
            end: 28,
            power: 100,
            react,
            reach: 118.0,
            kind: 0,
            interval: 0,
            area: false,
            pull: false,
            sound: None,
            spark: 0,
            spread: 0,
            group: Some(2),
            slide: Some(115.0),
            blow: Some((36.9, 9.2)),
            revenge: 8,
        }
    }

    #[test]
    fn revenge_follows_kh2_by_hit_kind_and_limits_follow_the_boss() {
        let data = data();
        let mut motion = data.motions[0].clone();
        motion.hits = vec![knock_hit(3)];
        motion.air_row = false;
        motion.ability = None;
        assert_eq!(default_revenge(&motion, 0), 8);
        motion.air_row = true;
        assert_eq!(default_revenge(&motion, 0), 12);
        motion.hits[0].kind = 1;
        assert_eq!(default_revenge(&motion, 0), 24);
        motion.hits[0].kind = 2;
        assert_eq!(default_revenge(&motion, 0), 28);
        motion.hits[0].interval = 10;
        assert_eq!(default_revenge(&motion, 0), 0, "a repeating window");
        motion.hits[0].interval = 0;
        motion.limit = true;
        assert_eq!(default_revenge(&motion, 0), 0, "Trinity Limit");
        assert_eq!(revenge_limit(241), 200.0);
        assert_eq!(revenge_limit(160), 75.0);
        assert_eq!(revenge_limit(1000), 100.0);
    }

    #[test]
    fn blows_ignore_hit_back_resistance_slides_do_not() {
        let rules = knock_rules();
        let blow = knock_hit(4);
        let flinch = knock_hit(3);
        // A blow lifts a victim the battle holds against pushes, grounded or
        // not.
        for grounded in [true, false] {
            let knock = knock_for(&rules, &blow, [0.0, 1.0], grounded, true, true).unwrap();
            assert_eq!(knock.rise, Some(-36.9));
        }
        // A slide needs a grounded victim free to be pushed back.
        assert!(knock_for(&rules, &flinch, [0.0, 1.0], true, true, false).is_some());
        assert!(knock_for(&rules, &flinch, [0.0, 1.0], true, true, true).is_none());
        assert!(knock_for(&rules, &flinch, [0.0, 1.0], false, true, false).is_none());
        // A victim that cannot move at all is left be.
        assert!(knock_for(&rules, &blow, [0.0, 1.0], true, false, false).is_none());
    }

    fn keyblade_settings() -> BTreeMap<String, i64> {
        [
            ("keyblade_class", 9),
            ("keyblade_set", 9),
            ("keyblade_outfit_set", 10),
            ("keyblade_first", 33),
            ("keyblade_last", 80),
            ("keyblade_base_class", 1),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    }

    #[test]
    fn the_keyblade_class_has_its_own_sets_and_reads_as_its_base_class() -> io::Result<()> {
        let keyblades = Keyblades::from_settings(&keyblade_settings())?.expect("keyblades");
        assert!(keyblades.holds(33) && keyblades.holds(80));
        assert!(!keyblades.holds(32) && !keyblades.holds(81));
        assert_eq!(keyblades.alias(9), 1);
        assert_eq!(keyblades.alias(3), 3);
        // The original classes keep their sets, outfit 3 its set 5.
        for class in 1..=4 {
            assert_eq!(
                jack_battle_set(class, 1, Some(&keyblades)),
                u16::from(class)
            );
            assert_eq!(jack_battle_set(class, 3, Some(&keyblades)), 5);
            assert_eq!(jack_battle_set(class, 1, None), u16::from(class));
        }
        assert_eq!(jack_battle_set(9, 1, Some(&keyblades)), 9);
        assert_eq!(jack_battle_set(9, 5, Some(&keyblades)), 9);
        assert_eq!(jack_battle_set(9, 3, Some(&keyblades)), 10);
        // Without the keys there is no Keyblade; a Keyblade cannot be its
        // own base class.
        assert_eq!(Keyblades::from_settings(&BTreeMap::new())?, None);
        let mut same = keyblade_settings();
        same.insert("keyblade_base_class".to_owned(), 9);
        assert!(Keyblades::from_settings(&same).is_err());
        Ok(())
    }
}
