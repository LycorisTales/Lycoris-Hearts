//! Mod feature `kh2-combo`'s magic: the six spells' casting data, MP and
//! MP Charge, the spells' attack rows and their attack volumes.
//!
//! Units: time in frame units (2 per 30 fps frame, 1 per Run); lengths in
//! the spell scripts' units unless a field says otherwise.
use super::kh2_abilities::{Abilities, MagicElement, Support};
use super::kh2_casters::SCALE;
use super::kh2_combo::Hit;
use std::collections::BTreeMap;
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Spells in table order.
pub const FIRE: u8 = 0;
pub const BLIZZARD: u8 = 1;
pub const THUNDER: u8 = 2;
pub const CURE: u8 = 3;
pub const MAGNET: u8 = 4;
pub const REFLECT: u8 = 5;
pub const SPELLS: usize = 6;

/// The element Boost abilities count for spell `spell`.
pub fn boost_element(spell: u8) -> Option<MagicElement> {
    match spell {
        FIRE => Some(MagicElement::Fire),
        BLIZZARD => Some(MagicElement::Blizzard),
        THUNDER => Some(MagicElement::Thunder),
        _ => None,
    }
}

/// The game's own damage element a spell hits with: Fire as Fire, Blizzard
/// as Water, Thunder as Wind; the rest none.
pub fn host_element(spell: u8) -> u8 {
    match spell {
        FIRE => 3,
        BLIZZARD => 2,
        THUNDER => 4,
        _ => 0,
    }
}

/// The spell an attack row belongs to.
pub fn spell_of_attack(id: u16) -> u8 {
    match id {
        502 => FIRE,
        248 => BLIZZARD,
        249..=251 => THUNDER,
        708 | 709 | 1247 => CURE,
        658 => MAGNET,
        _ => REFLECT,
    }
}

/// A turn toward the target while a casting motion plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CastTurn {
    pub start: u16,
    pub end: u16,
    /// Radians per tick.
    pub rate: f32,
    /// 28 turns toward the lock-on target, 22 the plain turn.
    pub kind: u8,
}

/// One casting motion as a spell uses it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CastMotion {
    /// The battle motion it is baked into.
    pub motion: u8,
    pub length: u16,
    pub blend: i16,
    /// The tick the spell itself starts.
    pub fire: u16,
    /// The tick of an instant turn to the target.
    pub snap: Option<u16>,
    /// Windows another action may cut in from.
    pub cancels: Vec<(u16, u16)>,
    /// Finisher-chain windows.
    pub chains: Vec<(u16, u16)>,
    pub turns: Vec<CastTurn>,
    /// Ticks in which the air height holds.
    pub holds: Vec<(u16, u16)>,
}

/// A spell's cost and its ground, finisher and air casting motions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpellData {
    /// 255 spends all MP (it always starts MP Charge).
    pub cost: u8,
    pub ground: Option<CastMotion>,
    pub finisher: Option<CastMotion>,
    pub air: Option<CastMotion>,
}

/// The magic part of the feature's data.
#[derive(Debug, Clone, PartialEq)]
pub struct Magic {
    pub spells: [SpellData; SPELLS],
    pub mp_max: i32,
    /// MP Charge's length.
    pub charge: f32,
    /// MP Charge shortened per MP gained during it.
    pub charge_per_mp: f32,
    /// An air cast's new jump height, in Jack's units.
    pub air_height: f32,
    /// The knock strengths attack rows may leave unset; `None` with an
    /// older pack.
    pub knock: Option<KnockDefaults>,
    /// The spells' attack rows, once the effect file gives them.
    pub attacks: Option<AttackTable>,
    /// The spell scripts (by spell) and their tier table, once the effect
    /// file gives them.
    pub scripts: Option<([Option<std::sync::Arc<[u8]>>; SPELLS], std::sync::Arc<[u8]>)>,
    /// The body points effects and scripts place at (bones 0x4001 and
    /// 0x4009); `None` with an older pack.
    pub points: [Option<BodyPoint>; 2],
    /// A turned-away swing's air recoil across, as a share of its speed per
    /// tick; `None` with an older pack.
    pub reflect_air_speed: Option<f32>,
    /// The MP gauge's sequence, once the effect file gives it.
    pub gauge: Option<std::sync::Arc<super::kh2_mp_gauge::Sequence>>,
}

/// A point on the body: an offset from the character's place along its
/// axes, raised by `lift` (script units).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BodyPoint {
    pub offset: [f32; 3],
    pub lift: f32,
}

impl BodyPoint {
    /// The point's matrix on a character whose own matrix (rows: axes, then
    /// its place) is `root`, its lift scaled by `scale`: the root's axes at
    /// the point.
    pub fn place(&self, root: [[f32; 4]; 4], scale: f32) -> [[f32; 4]; 4] {
        let o = self.offset;
        let mut out = root;
        for c in 0..3 {
            out[3][c] = o[0] * root[0][c] + o[1] * root[1][c] + o[2] * root[2][c] + root[3][c];
        }
        out[3][1] -= self.lift * scale;
        out
    }
}

/// The body points a pack's table names, by bone: 0x4001, then 0x4009.
pub const POINT_BONES: [u32; 2] = [0x4001, 0x4009];

impl Magic {
    /// `None` when the table carries no spells.
    pub fn from_settings(settings: &BTreeMap<String, i64>) -> io::Result<Option<Self>> {
        if !settings.contains_key("spell0_cost") {
            return Ok(None);
        }
        let get = |key: &str| {
            settings
                .get(key)
                .copied()
                .ok_or_else(|| invalid(format!("kh2-combo is missing `{key}`")))
        };
        let small = |key: &str| -> io::Result<u16> {
            u16::try_from(get(key)?).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
        };
        let windows = |key: &str, part: &str| -> io::Result<Vec<(u16, u16)>> {
            let mut out = Vec::new();
            for k in 0.. {
                let start = format!("{key}_{part}{k}_start");
                if !settings.contains_key(&start) {
                    break;
                }
                out.push((small(&start)?, small(&format!("{key}_{part}{k}_end"))?));
            }
            Ok(out)
        };
        let mut spells: [SpellData; SPELLS] = Default::default();
        for (element, spell) in spells.iter_mut().enumerate() {
            spell.cost = u8::try_from(get(&format!("spell{element}_cost"))?)
                .map_err(|_| invalid("spell cost out of range"))?;
            for (name, slot) in [
                ("ground", &mut spell.ground),
                ("finisher", &mut spell.finisher),
                ("air", &mut spell.air),
            ] {
                let key = format!("spell{element}_{name}");
                let Some(&motion) = settings.get(&format!("{key}_motion")) else {
                    continue;
                };
                let mut turns = Vec::new();
                for (k, (start, end)) in windows(&key, "turn")?.into_iter().enumerate() {
                    let rate = get(&format!("{key}_turn{k}_rate"))? as f32 / 1000.0;
                    turns.push(CastTurn {
                        start,
                        end,
                        rate: rate.to_radians(),
                        kind: small(&format!("{key}_turn{k}_kind"))? as u8,
                    });
                }
                *slot = Some(CastMotion {
                    motion: u8::try_from(motion)
                        .map_err(|_| invalid("cast motion out of range"))?,
                    length: small(&format!("{key}_length"))?,
                    blend: get(&format!("{key}_blend"))? as i16,
                    fire: small(&format!("{key}_fire"))?,
                    snap: settings
                        .get(&format!("{key}_snap"))
                        .map(|&v| u16::try_from(v).unwrap_or(0)),
                    cancels: windows(&key, "cancel")?,
                    chains: windows(&key, "chain")?,
                    turns,
                    holds: windows(&key, "hold")?,
                });
            }
        }
        Ok(Some(Self {
            spells,
            mp_max: get("mp_max")? as i32,
            charge: get("mp_charge")? as f32 / 1000.0,
            charge_per_mp: get("mp_charge_per_mp")? as f32 / 1000.0,
            air_height: get("magic_air_height")? as f32 / 1000.0,
            knock: (|| {
                let milli = |key: &str| settings.get(key).map(|&v| v as f32 / 1000.0);
                Some(KnockDefaults {
                    slide: milli("knock_default_slide")?,
                    flinch: milli("knock_default_flinch")?,
                    blow_up: milli("knock_default_blow_up")?,
                    blow_out: milli("knock_default_blow_out")?,
                })
            })(),
            attacks: None,
            scripts: None,
            gauge: None,
            reflect_air_speed: settings
                .get("reflect_air_speed")
                .map(|&v| v as f32 / 1_000_000.0),
            points: [1, 9].map(|kind| {
                let milli = |name: &str| {
                    settings
                        .get(&format!("magic_point{kind}_{name}"))
                        .map(|&v| v as f32 / 1000.0)
                };
                Some(BodyPoint {
                    offset: [milli("x")?, milli("y")?, milli("z")?],
                    lift: milli("lift")?,
                })
            }),
        }))
    }

    /// Takes the attack rows, scripts and tier table from the effect file.
    pub fn attach(&mut self, file: &[u8]) -> io::Result<()> {
        use super::kh2_trail::kh2_effects::bundle;
        let part = |tag: u32| {
            bundle::part(file, tag).ok_or_else(|| invalid(format!("no magic part {tag:#x}")))
        };
        let attacks = AttackTable::parse(part(bundle::SPELL_ATTACKS)?)?;
        let tiers: std::sync::Arc<[u8]> = part(bundle::SPELL_TIERS)?.into();
        let scripts = std::array::from_fn(|spell| {
            bundle::part(file, bundle::spell_script(spell as u8)).map(std::sync::Arc::from)
        });
        self.attacks = Some(attacks);
        self.scripts = Some((scripts, tiers));
        // An older effect file has no gauge, and an unreadable one is left
        // out: MP then goes undrawn.
        self.gauge = bundle::part(file, bundle::MP_GAUGE_SEQUENCE)
            .and_then(|bytes| super::kh2_mp_gauge::Sequence::parse(bytes).ok())
            .map(std::sync::Arc::new);
        Ok(())
    }

    /// The motion a cast of `spell` plays: the air one off the ground, the
    /// finisher one when the combo is at its finisher (and the spell has
    /// one), else the ground one. Also whether it is the finisher variant.
    pub fn cast_motion(&self, spell: u8, air: bool, finisher: bool) -> Option<(&CastMotion, bool)> {
        let data = self.spells.get(usize::from(spell))?;
        if air {
            return data.air.as_ref().map(|m| (m, false));
        }
        match (finisher, &data.finisher) {
            (true, Some(m)) => Some((m, true)),
            _ => data.ground.as_ref().map(|m| (m, false)),
        }
    }
}

/// The script variant (and attack sub-row) of a cast: level × 2 − 2, plus
/// 1 for the finisher.
pub fn variant(level: u8, finisher: bool) -> i32 {
    i32::from(level) * 2 - 2 + i32::from(finisher)
}

/// One attack row (48 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackRow(pub [u8; 48]);

impl AttackRow {
    fn half(&self, o: usize) -> u16 {
        u16::from_le_bytes([self.0[o], self.0[o + 1]])
    }
    /// Hits on one target from which this row takes over.
    pub fn from_hit(&self) -> u8 {
        self.0[0]
    }
    pub fn sub(&self) -> u8 {
        self.0[1]
    }
    pub fn id(&self) -> u16 {
        self.half(2)
    }
    /// 1 strikes, 3 guards, 6 heals.
    pub fn kind(&self) -> u8 {
        self.0[4]
    }
    /// The stat it is scaled by: 0 Strength, 1 Magic.
    pub fn stat(&self) -> u8 {
        self.0[5]
    }
    pub fn power(&self) -> u16 {
        self.half(6)
    }
    /// 1 Fire, 2 Blizzard, 3 Thunder.
    pub fn element(&self) -> u8 {
        self.0[9]
    }
    pub fn react(&self) -> u8 {
        self.0[10]
    }
    /// The hit spark category.
    pub fn spark(&self) -> u8 {
        self.0[11]
    }
    pub fn knock(&self) -> [i16; 2] {
        [self.half(12) as i16, self.half(14) as i16]
    }
    /// A pull's sideways swirl per frame.
    pub fn swirl(&self) -> i16 {
        self.half(16) as i16
    }
    pub fn flags(&self) -> u8 {
        self.0[0x12]
    }
    /// 2: a clash leaves this attack running.
    pub fn clash_keeps(&self) -> bool {
        self.0[0x13] == 2
    }
    /// Units before the same target can be hit again (0: once).
    pub fn interval(&self) -> u16 {
        self.half(0x26)
    }
    /// The sound a landed hit plays (`bank * 1000 + sound`; negative: none).
    pub fn sound(&self) -> i32 {
        i32::from_le_bytes([self.0[28], self.0[29], self.0[30], self.0[31]])
    }
    /// The hit spark's random spread.
    pub fn spread(&self) -> u8 {
        self.0[0x2d]
    }
    /// The word the two knock strengths share (0: the default blow).
    pub fn knock_word(&self) -> u32 {
        u32::from_le_bytes([self.0[12], self.0[13], self.0[14], self.0[15]])
    }

    /// The row as a hit of the combo's rules: its power, reaction, re-hit
    /// interval, sound, spark and knock strengths (in Jack's units).
    pub fn hit(&self, knock: &KnockDefaults) -> Hit {
        let [first, second] = self.knock();
        let react = self.react();
        let mut slide = if react == 3 {
            knock.flinch
        } else {
            knock.slide
        };
        if first != 0x7fff {
            slide = f32::from(first) * SCALE;
        }
        if matches!(react, 12 | 13) {
            slide *= 0.5;
        }
        let blow = if self.knock_word() != 0 {
            (f32::from(first) * SCALE, f32::from(second) * SCALE)
        } else {
            (knock.blow_up, knock.blow_out)
        };
        Hit {
            start: 0,
            end: 0,
            power: self.power(),
            react,
            reach: 0.0,
            kind: self.0[46],
            interval: self.interval(),
            area: true,
            pull: false,
            sound: u32::try_from(self.sound()).ok(),
            spark: self.spark(),
            spread: self.spread(),
            group: None,
            slide: Some(slide),
            blow: Some(blow),
            revenge: self.revenge(),
        }
    }

    /// What a landing adds to the victim's revenge counter (`+42`).
    pub fn revenge(&self) -> u8 {
        self.0[42]
    }
}

/// The knock strengths an attack row leaves unset, in Jack's units: a
/// slide's and a flinch's distance, and a blow's speeds up and out.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct KnockDefaults {
    pub slide: f32,
    pub flinch: f32,
    pub blow_up: f32,
    pub blow_out: f32,
}

/// The spells' attack rows, in table order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttackTable {
    pub rows: Vec<AttackRow>,
}

impl AttackTable {
    /// Reads the packed table: version, count, then the rows.
    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        let word = |o: usize| -> io::Result<u32> {
            bytes
                .get(o..o + 4)
                .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
                .ok_or_else(|| invalid("spell attack table is short"))
        };
        let count = word(4)? as usize;
        let mut rows = Vec::with_capacity(count);
        for i in 0..count {
            let at = 8 + 48 * i;
            let row = bytes
                .get(at..at + 48)
                .ok_or_else(|| invalid("spell attack table is short"))?;
            rows.push(AttackRow(row.try_into().unwrap_or([0; 48])));
        }
        Ok(Self { rows })
    }

    /// The index of row `(id, sub)`: the first-hit row, or the one before
    /// it when that row is marked as an alternate.
    pub fn find(&self, id: u16, sub: u8) -> Option<usize> {
        let at = self
            .rows
            .iter()
            .position(|r| r.id() == id && r.sub() == sub && r.from_hit() == 0)?;
        Some(if self.rows[at].0[0x25] == 2 && at > 0 {
            at - 1
        } else {
            at
        })
    }

    /// The row a hit uses once the target has taken `hits` from the
    /// attack's group: later rows of the same id and sub that start at or
    /// below that count take over.
    pub fn for_hit(&self, base: usize, hits: u8) -> &AttackRow {
        let first = &self.rows[base];
        let mut pick = first;
        for row in &self.rows[base + 1..] {
            if row.id() != first.id() || row.sub() != first.sub() {
                break;
            }
            if row.from_hit() <= hits {
                pick = row;
            }
        }
        pick
    }
}

const MP_SAVE_MAGIC: &[u8; 8] = b"LTKH2MP1";
const MP_SAVE_CHARGE_STEP: f32 = 60.0;

/// Jack's MP and MP Charge.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Mp {
    pub mp: i32,
    pub max: i32,
    /// MP Charge left, and its whole length (0: not charging).
    pub charge: f32,
    pub charge_total: f32,
}

/// MP holds finite values only, so equality is total.
impl Eq for Mp {}

impl Mp {
    pub fn full(max: i32) -> Self {
        Self {
            mp: max,
            max,
            ..Self::default()
        }
    }

    pub fn charging(&self) -> bool {
        self.charge_total > 0.0
    }

    /// Whether a spell may be cast: never during MP Charge; at any MP
    /// otherwise (spending past zero starts the charge).
    pub fn can_cast(&self) -> bool {
        !self.charging()
    }

    /// The spell fired: spend `cost`; spending past zero starts MP Charge
    /// with MP at 0. Landing exactly on 0 does not.
    pub fn spend(&mut self, cost: u8, magic: &Magic) {
        let left = self.mp - i32::from(cost);
        if left < 0 {
            self.mp = 0;
            self.charge = magic.charge;
            self.charge_total = magic.charge;
        } else {
            self.mp = left.clamp(0, self.max);
        }
    }

    /// MP gained (an item, MP Rage): during MP Charge it shortens the
    /// charge instead.
    pub fn gain(&mut self, amount: i32, magic: &Magic) {
        self.gain_by(amount, magic.charge_per_mp);
    }

    /// [`Mp::gain`] with MP Charge shortened by `charge_per_mp` units per MP.
    pub fn gain_by(&mut self, amount: i32, charge_per_mp: f32) {
        if amount <= 0 {
            return;
        }
        if self.charging() {
            self.charge -= amount as f32 * charge_per_mp;
        } else {
            self.mp = self.mp.saturating_add(amount).clamp(0, self.max);
        }
    }

    /// MP full again, MP Charge ended.
    pub fn refill(&mut self) {
        self.mp = self.max;
        self.charge = 0.0;
        self.charge_total = 0.0;
    }

    /// MP Rage: a hit that cost `damage` HP of `hp_max`.
    pub fn rage(
        &mut self,
        abilities: &Abilities,
        support: &Support,
        damage: u32,
        hp_max: u32,
        magic: &Magic,
    ) {
        if self.charging() {
            return;
        }
        let gained = abilities.mp_rage(support, damage, hp_max);
        self.gain(i32::try_from(gained).unwrap_or(i32::MAX), magic);
    }

    /// `dt` units of MP Charge at `rate` (MP Haste); at its end MP refills.
    pub fn tick(&mut self, dt: f32, rate: f32) {
        if !self.charging() {
            return;
        }
        self.charge -= dt * rate;
        if self.charge <= 0.0 {
            self.mp = self.max;
            self.charge = 0.0;
            self.charge_total = 0.0;
        }
    }

    /// The file beside a save slot: MP and MP max as bytes, then MP Charge
    /// left and in all, each in whole 60-unit steps (truncated).
    pub fn to_bytes(&self) -> Vec<u8> {
        let steps = |units: f32| (units / MP_SAVE_CHARGE_STEP) as i32 as u8;
        let mut bytes = MP_SAVE_MAGIC.to_vec();
        bytes.extend_from_slice(&[
            self.mp as u8,
            self.max as u8,
            steps(self.charge),
            steps(self.charge_total),
        ]);
        bytes
    }

    /// Reads [`Mp::to_bytes`]; MP above the max comes back at the max.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let [mp, max, charge, total] = bytes
            .strip_prefix(MP_SAVE_MAGIC.as_slice())
            .and_then(|rest| <[u8; 4]>::try_from(rest).ok())
            .ok_or_else(|| invalid("MP file is invalid"))?;
        Ok(Self {
            mp: i32::from(mp.min(max)),
            max: i32::from(max),
            charge: f32::from(charge) * MP_SAVE_CHARGE_STEP,
            charge_total: f32::from(total) * MP_SAVE_CHARGE_STEP,
        })
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.mp as u32);
        fold(self.max as u32);
        fold(self.charge.to_bits());
        fold(self.charge_total.to_bits());
    }
}

/// Attack flag: placed at least once.
pub const PLACED: u32 = 1;
/// Attack flag: struck a target.
pub const STRUCK: u32 = 2;
/// Attack flag: moved more than 2·dt since the last placing (swept).
pub const MOVING: u32 = 4;
/// Attack flags: hit a wall.
pub const WALL: u32 = 8 | 0x10;
/// Attack flag: clashed with another attack.
pub const CLASHED: u32 = 0x200;

/// One spell attack volume.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Volume {
    /// The attack row (its index in the table) and its sub-row.
    pub row: usize,
    pub sub: u8,
    /// Shared with its duplicates: one hit record per target for all.
    pub serial: u32,
    pub across: f32,
    pub height: f32,
    pub pos: [f32; 3],
    pub prev: [f32; 3],
    pub flags: u32,
    /// Enemy attacks it has stopped.
    pub clashes: u8,
    /// Freed by its script; gone after this frame.
    pub freed: bool,
}

impl Volume {
    pub fn new(row: usize, sub: u8, serial: u32) -> Self {
        Self {
            row,
            sub,
            serial,
            across: 0.0,
            height: 0.0,
            pos: [0.0; 3],
            prev: [0.0; 3],
            flags: 0,
            clashes: 0,
            freed: false,
        }
    }

    /// Radii: across and up/down (`height` ≤ 0 means a sphere).
    pub fn set_radius(&mut self, across: f32, height: f32) {
        self.across = across;
        self.height = if height > 0.0 { height } else { across };
    }

    /// Moves it; a move over 2·dt since the last one sweeps the gap.
    pub fn set_pos(&mut self, pos: [f32; 3], dt: f32) {
        if self.flags & PLACED != 0 {
            self.prev = self.pos;
            let d: f32 = (0..3)
                .map(|i| (pos[i] - self.pos[i]).powi(2))
                .sum::<f32>()
                .sqrt();
            if d > 2.0 * dt {
                self.flags |= MOVING;
            } else {
                self.flags &= !MOVING;
            }
        } else {
            self.prev = pos;
        }
        self.pos = pos;
        self.flags |= PLACED;
    }

    /// Whether the attack has hit anything, a wall or another attack.
    pub fn is_hit(&self) -> bool {
        self.flags & (STRUCK | WALL | CLASHED) != 0
    }

    /// The centres its collision tests this frame: from the new place back
    /// toward the old one, a step of the smaller radius apart.
    pub fn samples(&self) -> Vec<[f32; 3]> {
        let step = self.across.min(self.height);
        if step <= 0.0 {
            return Vec::new();
        }
        let mut pos = self.pos;
        let (dir, mut len) = if self.flags & MOVING != 0 {
            let d = [
                self.prev[0] - self.pos[0],
                self.prev[1] - self.pos[1],
                self.prev[2] - self.pos[2],
            ];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let k = if len == 0.0 { 0.0 } else { step / len };
            (d.map(|v| v * k), len)
        } else {
            ([0.0; 3], 0.0)
        };
        let mut out = Vec::new();
        loop {
            out.push(pos);
            for i in 0..3 {
                pos[i] += dir[i];
            }
            len -= step;
            if step * 0.5 >= len {
                break;
            }
        }
        out
    }
}

/// What a target remembers of one attack serial: hits taken in its group,
/// and the time before it can be hit again.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitRecord {
    pub serial: u32,
    pub hits: u8,
    /// Units left before a re-hit (`None`: never again).
    pub wait: Option<f32>,
}

impl HitRecord {
    /// Whether the serial may hit now.
    pub fn ready(&self) -> bool {
        self.wait.is_some_and(|w| w <= 0.0)
    }

    /// A hit landed: count it and wait `interval` (0: never again).
    pub fn landed(&mut self, interval: u16) {
        self.hits = self.hits.saturating_add(1);
        self.wait = (interval > 0).then_some(f32::from(interval));
    }

    pub fn tick(&mut self, dt: f32) {
        if let Some(w) = self.wait.as_mut() {
            *w -= dt;
        }
    }
}

/// Heal amount: (Magic × power + 99) / 100.
pub fn heal_amount(magic_stat: i32, power: u16) -> i32 {
    (magic_stat * i32::from(power) + 99) / 100
}

/// A cast in progress: its script, its motion and the motion's progress.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cast {
    /// The script machine's id for the cast.
    pub magic: u32,
    pub spell: u8,
    pub level: u8,
    /// The battle motion it plays and its windows' source.
    pub motion: u8,
    pub kind: CastKind,
    /// Ticks into the motion.
    pub tick: u16,
    /// The spell tick has come (the spell runs, MP is spent).
    pub fired: bool,
    /// The cast's script has run its first frame.
    pub started: bool,
    /// The motion still plays; once something else takes over the cast is
    /// over and a spell not yet fired never fires.
    pub live: bool,
    /// The motion has been seen playing.
    #[serde(default)]
    pub seen: bool,
    /// A turn window ran on the last tick.
    #[serde(default)]
    pub turning: bool,
    /// The game tick the cast began on.
    #[serde(default)]
    pub begun: u64,
}

/// Which of a spell's casting motions a cast plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CastKind {
    Ground,
    Finisher,
    Air,
}

/// One spell attack volume and what it hits with.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpellAttack {
    pub volume: Volume,
    /// The spell table its hit sparks come from (element, level); `None`
    /// for the shared system table.
    pub sparks: Option<(u8, u8)>,
    /// The spell that made it.
    pub spell: u8,
}

/// An enemy a pulling attack holds: it swirls around the attack's centre
/// at `distance` until the attack is gone.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tornado {
    pub victim: crate::actors::ActorId,
    /// The attack holding it.
    pub attack: u32,
    /// The centre it swirls around, in Jack's units.
    pub centre: [f32; 3],
    /// The distance it is held at and the sideways swirl, per unit (KH2
    /// units).
    pub distance: f32,
    pub swirl: f32,
    /// It faced the attack when held: it faces the centre, else away.
    #[serde(default)]
    pub front: bool,
    /// It was off the ground when held: let go, it does not hop.
    #[serde(default)]
    pub flying: bool,
    /// Its last tick's move (Jack's units), carried into the hop.
    #[serde(default)]
    pub moved: [f32; 3],
}

impl Tornado {
    /// The way it faces from its centre `centre` (Jack's units): toward
    /// the attack's centre when it was held facing it, else away.
    pub fn facing(&self, centre: [f32; 3]) -> [f32; 3] {
        let sign = if self.front { 1.0 } else { -1.0 };
        std::array::from_fn(|i| (self.centre[i] - centre[i]) * sign)
    }

    /// The victim's move for `dt` units from its centre `position` (Jack's
    /// units): toward the held distance, at most 20 KH2 units a unit, plus
    /// the swirl across.
    pub fn velocity(&self, position: [f32; 3], dt: f32) -> [f32; 3] {
        let d: [f32; 3] = std::array::from_fn(|i| (self.centre[i] - position[i]) / SCALE);
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if length <= 0.0 {
            return [0.0; 3];
        }
        let unit = d.map(|v| v / length);
        let pull = ((length - self.distance) * 0.1).clamp(-20.0, 20.0);
        let flat = (unit[0] * unit[0] + unit[2] * unit[2]).sqrt();
        let tangent = if flat > 0.0 {
            [unit[2] / flat, 0.0, -unit[0] / flat]
        } else {
            [0.0; 3]
        };
        std::array::from_fn(|i| (unit[i] * pull + tangent[i] * self.swirl) * dt * SCALE)
    }
}

/// Jack's spells in the battle: the script machine, the cast in progress,
/// the spell attacks and what each enemy remembers of them. Saved with the
/// battle plugins.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Spells {
    pub machine: Option<::kh2_magic::Machine>,
    pub cast: Option<Cast>,
    pub attacks: BTreeMap<u32, SpellAttack>,
    pub next_attack: u32,
    /// Per enemy, its record of each attack serial.
    pub records: Vec<(crate::actors::ActorId, HitRecord)>,
    /// Runs since the battle began: the scripts run on every second one.
    pub runs: u32,
    /// Units left in which no hit lands on Jack (Leaf Bracer).
    pub star: f32,
    pub tornadoes: Vec<Tornado>,
    /// The target Jack held when the last cast began.
    #[serde(default)]
    pub target: Option<crate::actors::ActorId>,
    /// The command steps: casts and swings in a row, and finisher chains.
    #[serde(default)]
    pub steps: Steps,
    /// Enemy swings a barrier turned away, until each swing ends.
    #[serde(default)]
    pub reflected: Vec<Reflected>,
    /// The spells' effects as the scripts see them.
    #[serde(default)]
    pub effects: Vec<SpellEffect>,
    /// The last effect handle given out.
    #[serde(default)]
    pub next_effect: u32,
}

/// A spell effect's own state: what the scripts read of it (place,
/// liveness, fade) and what its picture is rebuilt from.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpellEffect {
    pub handle: u32,
    /// Its spell table (element, level) and row there.
    pub table: (u8, u8),
    pub row: u32,
    /// The character whose bone it follows; `None` stands on its own place.
    pub owner: Option<crate::actors::ActorId>,
    /// Its row's offset (KH2 units).
    pub offset: [f32; 3],
    /// Position, angles and scale (KH2 units) of an effect with no owner.
    pub free: Option<([f32; 3], [f32; 3], [f32; 3])>,
    /// Where a bound effect stood at its last update (KH2 units).
    pub bound: Option<[f32; 3]>,
    /// The bone as last read, and the world it was last placed at.
    pub bone: Option<[[f32; 4]; 4]>,
    pub placed: Option<[[f32; 4]; 4]>,
    /// The fade left and its change per unit.
    pub fade: Option<(f32, f32)>,
    /// Its sound (ids above 0 only) and the time before it plays.
    pub sound: Option<(u32, f32)>,
    /// Runs it has stepped, in stretches held still or not.
    pub runs: u32,
    pub held: Vec<(bool, u32)>,
    /// The step before which it was asked to finish.
    pub ending: Option<u32>,
}

impl SpellEffect {
    /// Where it stands (KH2 units): its own place, else where its bone put
    /// it at the last update, else its row's offset. Its sound plays here.
    pub fn place(&self) -> [f32; 3] {
        match (self.free, self.bound) {
            (Some((position, ..)), _) => position,
            (None, Some(bound)) => bound,
            (None, None) => self.offset,
        }
    }

    /// One step taken, held still or not.
    pub fn stepped(&mut self, held: bool) {
        self.runs += 1;
        match self.held.last_mut() {
            Some((h, count)) if *h == held => *count += 1,
            _ => self.held.push((held, 1)),
        }
    }

    /// Whether it has been asked to finish by step `step`.
    pub fn ending_by(&self, step: u32) -> bool {
        self.ending.is_some_and(|at| at <= step)
    }

    /// Fades it out over `time` units from its fade now.
    pub fn fade_out(&mut self, time: f32) {
        let fade = self.fade.map_or(1.0, |(fade, _)| fade);
        self.fade = Some((fade, -fade / time));
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.handle);
        fold(u32::from(self.table.0) | u32::from(self.table.1) << 8);
        fold(self.row);
        fold(self.owner.map_or(u32::MAX, |o| u32::from(o.index)));
        let place = self.place();
        for value in place {
            fold(value.to_bits());
        }
        if let Some((p, a, k)) = self.free {
            for value in p.iter().chain(&a).chain(&k) {
                fold(value.to_bits());
            }
        }
        if let Some((fade, rate)) = self.fade {
            fold(fade.to_bits());
            fold(rate.to_bits());
        }
        if let Some((clip, wait)) = self.sound {
            fold(clip);
            fold(wait.to_bits());
        }
        fold(self.runs);
        fold(self.ending.map_or(u32::MAX, |at| at));
    }
}

/// An enemy swing a barrier turned away: the barriers it touched, each
/// counted once. It hits nobody for the rest of its life.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reflected {
    pub attacker: crate::actors::ActorId,
    pub barriers: Vec<u32>,
    /// A clash spark showed for it.
    #[serde(default)]
    pub sparked: bool,
}

/// Steps counted across one string of casts and swings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Steps {
    /// Commands in the string, from 1.
    pub count: u8,
    /// Finisher chains taken, from 1.
    pub chains: u8,
}

/// How a command window let a cast in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// From a standing state: the string starts over.
    Free,
    /// Inside a cancel window: one more step.
    Cancel,
    /// Inside a finisher-chain window: one more step and chain; the cast
    /// is a finisher.
    Chain,
}

impl Steps {
    /// The steps after `grant` (each held to 100).
    pub fn after(self, grant: Grant) -> Self {
        let up = |v: u8| if v < 100 { v + 1 } else { v };
        match grant {
            Grant::Free => Self {
                count: 1,
                chains: 1,
            },
            Grant::Cancel => Self {
                count: up(self.count),
                ..self
            },
            Grant::Chain => Self {
                count: up(self.count),
                chains: up(self.chains),
            },
        }
    }
}

/// What a running command's windows let in: its finisher-chain window
/// while fewer chains than `finishers` were taken, else its cancel window;
/// either only when `allow` (an attack needs a strike since the last
/// command, or Combo Master; a cast always may).
pub fn window_grant(
    in_chain: bool,
    in_cancel: bool,
    allow: bool,
    steps: Steps,
    finishers: u8,
) -> Option<Grant> {
    if in_chain && allow && steps.chains < finishers {
        Some(Grant::Chain)
    } else if in_cancel && allow {
        Some(Grant::Cancel)
    } else {
        None
    }
}

/// The shared block a barrier spell keeps its effect in, and the word.
pub const BARRIER_BLOCK: u32 = 0x10002;
pub const BARRIER_EFFECT: u32 = 4;

impl Spells {
    /// Fire's cast entry starts row 0 on the weapon tip. Its release entry
    /// ends the loop, but an interrupted cast never runs that entry.
    pub(crate) fn end_fire_charge(&mut self, caster: crate::actors::ActorId) {
        for effect in &mut self.effects {
            if effect.table.0 == FIRE && effect.row == 0 && effect.owner == Some(caster) {
                effect.ending.get_or_insert(effect.runs);
            }
        }
    }

    /// A fresh effect handle.
    pub fn new_effect(&mut self) -> u32 {
        self.next_effect = self.next_effect.wrapping_add(1).max(1);
        self.next_effect
    }

    pub fn effect(&self, handle: u32) -> Option<&SpellEffect> {
        self.effects.iter().find(|e| e.handle == handle)
    }

    pub fn effect_mut(&mut self, handle: u32) -> Option<&mut SpellEffect> {
        self.effects.iter_mut().find(|e| e.handle == handle)
    }

    /// A fresh attack handle.
    pub fn new_attack(&mut self) -> u32 {
        self.next_attack = self.next_attack.wrapping_add(1).max(1);
        self.next_attack
    }

    /// Whether a barrier spell's effect stands now.
    pub fn barrier(&self) -> bool {
        self.machine
            .as_ref()
            .and_then(|machine| machine.shared_word(BARRIER_BLOCK, BARRIER_EFFECT))
            .is_some_and(|effect| effect != 0)
    }

    /// Whether hits on Jack are dropped now: a barrier stands, or Leaf
    /// Bracer's protection lasts.
    pub fn shielded(&self) -> bool {
        self.star > 0.0 || self.barrier()
    }

    /// The record `victim` keeps of `serial`, made when missing.
    pub fn record(&mut self, victim: crate::actors::ActorId, serial: u32) -> &mut HitRecord {
        let at = match self
            .records
            .iter()
            .position(|(v, r)| *v == victim && r.serial == serial)
        {
            Some(at) => at,
            None => {
                self.records.push((
                    victim,
                    HitRecord {
                        serial,
                        hits: 0,
                        wait: Some(0.0),
                    },
                ));
                self.records.len() - 1
            }
        };
        &mut self.records[at].1
    }

    /// Records of serials no attack uses any more go.
    pub fn forget(&mut self) {
        let attacks = &self.attacks;
        self.records.retain(|(_, record)| {
            attacks
                .values()
                .any(|attack| attack.volume.serial == record.serial)
        });
    }

    /// Whether nothing runs: no script, cast, attack or hold.
    pub fn idle(&self) -> bool {
        self.cast.is_none()
            && self.reflected.is_empty()
            && self.effects.is_empty()
            && self.attacks.is_empty()
            && self.tornadoes.is_empty()
            && self.star <= 0.0
            && self.machine.as_ref().is_none_or(|m| m.list.is_empty())
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(0x4b32_4d47);
        if let Some(machine) = &self.machine {
            machine.fold_digest(fold);
        }
        if let Some(cast) = &self.cast {
            for v in [
                cast.magic,
                u32::from(cast.spell),
                u32::from(cast.level),
                u32::from(cast.motion),
                cast.kind as u32,
                u32::from(cast.tick),
                u32::from(cast.fired)
                    | u32::from(cast.started) << 1
                    | u32::from(cast.live) << 2
                    | u32::from(cast.seen) << 3
                    | u32::from(cast.turning) << 4,
                cast.begun as u32,
                (cast.begun >> 32) as u32,
            ] {
                fold(v);
            }
        }
        fold(self.attacks.len() as u32);
        for (&id, attack) in &self.attacks {
            let v = &attack.volume;
            fold(id);
            fold(v.row as u32);
            fold(v.serial);
            fold(v.flags);
            fold(u32::from(v.clashes));
            for value in [v.across, v.height, v.pos[0], v.pos[1], v.pos[2]] {
                fold(value.to_bits());
            }
        }
        fold(self.records.len() as u32);
        for (victim, record) in &self.records {
            fold(u32::from(victim.index));
            fold(record.serial);
            fold(u32::from(record.hits));
            fold(record.wait.map_or(u32::MAX, f32::to_bits));
        }
        fold(self.runs);
        fold(self.star.to_bits());
        fold(self.target.map_or(u32::MAX, |t| u32::from(t.index)));
        fold(u32::from(self.steps.count) | u32::from(self.steps.chains) << 8);
        fold(self.effects.len() as u32);
        for effect in &self.effects {
            effect.fold_digest(fold);
        }
        fold(self.next_effect);
        fold(self.reflected.len() as u32);
        for swing in &self.reflected {
            fold(u32::from(swing.attacker.index));
            fold(swing.barriers.len() as u32 | u32::from(swing.sparked) << 31);
            for &barrier in &swing.barriers {
                fold(barrier);
            }
        }
        for tornado in &self.tornadoes {
            fold(u32::from(tornado.victim.index));
            fold(tornado.attack);
            fold(u32::from(tornado.front) | u32::from(tornado.flying) << 1);
            for value in [
                tornado.distance,
                tornado.swirl,
                tornado.moved[0],
                tornado.moved[1],
                tornado.moved[2],
            ] {
                fold(value.to_bits());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn magic() -> Magic {
        Magic {
            spells: Default::default(),
            mp_max: 100,
            charge: 3000.0,
            charge_per_mp: 12.0,
            air_height: 40.0,
            knock: None,
            attacks: None,
            scripts: None,
            points: [None; 2],
            reflect_air_speed: None,
            gauge: None,
        }
    }

    #[test]
    fn overspending_starts_the_charge_but_landing_on_zero_does_not() {
        let m = magic();
        let mut mp = Mp::full(100);
        mp.spend(30, &m);
        assert_eq!(mp.mp, 70);
        mp.spend(70, &m);
        assert_eq!((mp.mp, mp.charging()), (0, false));
        assert!(mp.can_cast());
        mp.spend(12, &m);
        assert!(mp.charging());
        assert_eq!(mp.charge, 3000.0);
        assert!(!mp.can_cast());
    }

    #[test]
    fn cure_always_charges() {
        let m = magic();
        let mut mp = Mp::full(100);
        mp.spend(255, &m);
        assert!(mp.charging());
    }

    #[test]
    fn the_charge_runs_down_at_the_haste_rate_and_refills() {
        let m = magic();
        let mut mp = Mp::full(100);
        mp.spend(255, &m);
        for _ in 0..999 {
            mp.tick(2.0, 1.5);
        }
        assert!(mp.charging());
        mp.tick(2.0, 1.5);
        assert!(!mp.charging());
        assert_eq!(mp.mp, 100);
    }

    #[test]
    fn mp_gained_while_charging_shortens_it() {
        let m = magic();
        let mut mp = Mp::full(100);
        mp.spend(255, &m);
        mp.gain(10, &m);
        assert_eq!(mp.charge, 3000.0 - 120.0);
        assert_eq!(mp.mp, 0);
    }

    #[test]
    fn the_mp_file_keeps_the_charge_in_whole_steps() {
        let m = magic();
        let mut mp = Mp::full(100);
        mp.spend(30, &m);
        assert_eq!(Mp::from_bytes(&mp.to_bytes()).unwrap(), mp);
        mp.spend(255, &m);
        mp.tick(1.0, 1.0);
        let read = Mp::from_bytes(&mp.to_bytes()).unwrap();
        assert_eq!((read.mp, read.max), (0, 100));
        assert_eq!((read.charge, read.charge_total), (2940.0, 3000.0));
        let mut over = MP_SAVE_MAGIC.to_vec();
        over.extend_from_slice(&[120, 100, 0, 0]);
        assert_eq!(Mp::from_bytes(&over).unwrap().mp, 100);
        assert!(Mp::from_bytes(b"LTKH2MP1").is_err());
    }

    #[test]
    fn a_fast_volume_sweeps_back_along_its_move() {
        let mut v = Volume::new(0, 0, 1);
        v.set_radius(80.0, 0.0);
        v.set_pos([0.0, 0.0, 0.0], 2.0);
        assert_eq!(v.samples(), [[0.0; 3]]);
        v.set_pos([0.0, 0.0, 200.0], 2.0);
        assert_eq!(v.samples(), [[0.0, 0.0, 200.0], [0.0, 0.0, 120.0]]);
        v.set_pos([0.0, 0.0, 203.0], 2.0);
        assert_eq!(v.samples().len(), 1, "a short move is no sweep");
    }

    #[test]
    fn a_target_is_hit_again_only_after_the_interval() {
        let mut r = HitRecord {
            serial: 1,
            hits: 0,
            wait: Some(0.0),
        };
        assert!(r.ready());
        r.landed(18);
        assert!(!r.ready());
        for _ in 0..9 {
            r.tick(2.0);
        }
        assert!(r.ready());
        r.landed(0);
        r.tick(1000.0);
        assert!(!r.ready(), "interval 0 hits once");
        assert_eq!(r.hits, 2);
    }

    #[test]
    fn later_rows_take_over_by_hit_count() {
        let row = |hit: u8, power: u16| {
            let mut b = [0u8; 48];
            b[0] = hit;
            b[2..4].copy_from_slice(&502u16.to_le_bytes());
            b[6..8].copy_from_slice(&power.to_le_bytes());
            AttackRow(b)
        };
        let t = AttackTable {
            rows: vec![row(0, 50), row(2, 150)],
        };
        let base = t.find(502, 0).unwrap();
        assert_eq!(t.for_hit(base, 0).power(), 50);
        assert_eq!(t.for_hit(base, 1).power(), 50);
        assert_eq!(t.for_hit(base, 2).power(), 150);
    }

    #[test]
    fn a_row_maps_onto_the_combo_hit() {
        let defaults = KnockDefaults {
            slide: 10.0,
            flinch: 5.0,
            blow_up: 7.0,
            blow_out: 3.0,
        };
        let mut b = [0u8; 48];
        b[6..8].copy_from_slice(&250u16.to_le_bytes());
        b[10] = 3;
        b[12..14].copy_from_slice(&0x7fffu16.to_le_bytes());
        b[28..32].copy_from_slice(&(-1i32).to_le_bytes());
        b[0x26..0x28].copy_from_slice(&18u16.to_le_bytes());
        let hit = AttackRow(b).hit(&defaults);
        assert_eq!((hit.power, hit.react, hit.interval), (250, 3, 18));
        assert_eq!(
            hit.slide,
            Some(5.0),
            "an unset strength flinches by default"
        );
        assert_eq!(hit.sound, None);
        b[12..14].copy_from_slice(&40i16.to_le_bytes());
        b[14..16].copy_from_slice(&120i16.to_le_bytes());
        let hit = AttackRow(b).hit(&defaults);
        assert_eq!(hit.slide, Some(40.0 * SCALE));
        assert_eq!(hit.blow, Some((40.0 * SCALE, 120.0 * SCALE)));
    }

    #[test]
    fn a_held_enemy_is_drawn_to_its_distance_and_swirled() {
        let tornado = Tornado {
            victim: crate::actors::ActorId {
                index: 3,
                generation: 0,
            },
            attack: 1,
            centre: [0.0; 3],
            distance: 40.0,
            swirl: -3.0,
            front: true,
            flying: false,
            moved: [0.0; 3],
        };
        // Far out on +x: pulled in by at most 20 a unit, swirled along z
        // (the tangent is the pull turned a quarter about y).
        let v = tornado.velocity([1000.0 * SCALE, 0.0, 0.0], 1.0);
        assert!((v[0] + 20.0 * SCALE).abs() < 1e-3, "{v:?}");
        assert!((v[2] + 3.0 * SCALE).abs() < 1e-3, "{v:?}");
        // Held facing the attack it faces the centre, else away.
        let p = [10.0, 0.0, 0.0];
        assert_eq!(tornado.facing(p), [-10.0, 0.0, 0.0]);
        let back = Tornado {
            front: false,
            ..tornado
        };
        assert_eq!(back.facing(p), [10.0, 0.0, 0.0]);
        // At the held distance only the swirl moves it.
        let v = tornado.velocity([40.0 * SCALE, 0.0, 0.0], 1.0);
        assert!(v[0].abs() < 1e-3, "{v:?}");
    }

    #[test]
    fn leaf_bracer_shields_and_records_rearm() {
        let mut spells = Spells::default();
        assert!(!spells.shielded());
        spells.star = 60.0;
        assert!(spells.shielded());
        let victim = crate::actors::ActorId {
            index: 2,
            generation: 0,
        };
        spells.record(victim, 7).landed(0);
        assert!(!spells.record(victim, 7).ready());
        spells.forget();
        assert!(spells.records.is_empty(), "no attack keeps serial 7");
    }

    #[test]
    fn steps_count_up_through_windows_and_start_over_standing() {
        let s = Steps::default().after(Grant::Free);
        assert_eq!((s.count, s.chains), (1, 1));
        let s = s.after(Grant::Cancel).after(Grant::Chain);
        assert_eq!((s.count, s.chains), (3, 2));
        let held = Steps {
            count: 100,
            chains: 100,
        };
        assert_eq!(held.after(Grant::Chain), held);
        assert_eq!(s.after(Grant::Free), Steps::default().after(Grant::Free));
    }

    #[test]
    fn a_window_lets_a_command_in_only_when_allowed_and_chains_up_to_the_limit() {
        let one = Steps {
            count: 2,
            chains: 1,
        };
        assert_eq!(window_grant(true, true, true, one, 2), Some(Grant::Chain));
        assert_eq!(window_grant(true, true, true, one, 1), Some(Grant::Cancel));
        assert_eq!(window_grant(true, false, true, one, 1), None);
        assert_eq!(window_grant(false, true, true, one, 2), Some(Grant::Cancel));
        // An attack with no strike since the last command waits.
        assert_eq!(window_grant(true, true, false, one, 2), None);
        assert_eq!(window_grant(false, false, true, one, 2), None);
    }

    #[test]
    fn a_body_point_rises_by_its_lift_along_the_axes() {
        let point = BodyPoint {
            offset: [0.0, 0.0, 10.0],
            lift: 85.0,
        };
        // Facing +x: the offset's z runs along +x; up is −y.
        let root = [
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [5.0, 0.0, 7.0, 1.0],
        ];
        let m = point.place(root, 1.0);
        assert_eq!(m[3], [15.0, -85.0, 7.0, 1.0]);
        assert_eq!(point.place(root, 0.5)[3][1], -42.5);
    }

    #[test]
    fn a_spell_effect_sounds_where_it_stands_and_keeps_its_steps() {
        let mut effect = SpellEffect {
            handle: 1,
            table: (3, 1),
            row: 2,
            owner: None,
            offset: [1.0, 2.0, 3.0],
            free: None,
            bound: None,
            bone: None,
            placed: None,
            fade: None,
            sound: Some((307, 0.0)),
            runs: 0,
            held: Vec::new(),
            ending: None,
        };
        assert_eq!(effect.place(), [1.0, 2.0, 3.0]);
        effect.bound = Some([4.0, 5.0, 6.0]);
        assert_eq!(effect.place(), [4.0, 5.0, 6.0]);
        effect.free = Some(([7.0; 3], [0.0; 3], [1.0; 3]));
        assert_eq!(effect.place(), [7.0; 3]);
        for held in [false, false, true, false] {
            effect.stepped(held);
        }
        assert_eq!(effect.runs, 4);
        assert_eq!(effect.held, [(false, 2), (true, 1), (false, 1)]);
        effect.ending = Some(3);
        assert!(!effect.ending_by(2) && effect.ending_by(3));
        effect.fade_out(10.0);
        assert_eq!(effect.fade, Some((1.0, -0.1)));
    }

    #[test]
    fn interrupted_fire_ends_only_the_casters_charge_loop() {
        use crate::actors::ActorId;
        let jack = ActorId {
            index: 1,
            generation: 1,
        };
        let other = ActorId {
            index: 2,
            generation: 1,
        };
        let mut spells = Spells::default();
        for (element, level, row, owner) in [
            (FIRE, 1, 0, jack),
            (FIRE, 2, 0, jack),
            (FIRE, 3, 0, jack),
            (FIRE, 1, 1, jack),
            (FIRE, 1, 2, jack),
            (FIRE, 1, 0, other),
            (1, 1, 0, jack),
        ] {
            let handle = spells.new_effect();
            spells.effects.push(SpellEffect {
                handle,
                table: (element, level),
                row,
                owner: Some(owner),
                offset: [0.0; 3],
                free: None,
                bound: None,
                bone: None,
                placed: None,
                fade: None,
                sound: None,
                runs: 5,
                held: vec![(false, 5)],
                ending: None,
            });
        }
        spells.effects[1].ending = Some(3);
        spells.end_fire_charge(jack);
        assert_eq!(
            spells.effects.iter().map(|e| e.ending).collect::<Vec<_>>(),
            [Some(5), Some(3), Some(5), None, None, None, None]
        );
    }

    #[test]
    fn heals_round_up() {
        assert_eq!(heal_amount(10, 400), 40);
        assert_eq!(heal_amount(7, 250), 18);
    }
}
