//! Scan: the enemy HP gauge over Jack's target, drawn from the HUD's gauge
//! sequence as KH2 draws it.
//!
//! The gauge counts in units: one bar holds [`BAR`] of them and each full
//! bar beyond the one shown is a pip under it, [`PIPS`] at most. An enemy's
//! HP becomes units at its level's HP per bar ([`Scale`]); an enemy past
//! [`MOST`] units shows a full gauge. A hit restarts the drain, which shows
//! what the hit took, and the pip of a bar it emptied drains too.
use super::kh2_mp_gauge::{Clock, Quad, Sequence};
use crate::actors::ActorId;
use std::{collections::BTreeMap, io};

/// The gauge's anchor (its right end) and its HP tag.
pub const BASE: u16 = 38;
/// The whole bar, faint, behind a top bar that holds less than a bar.
pub const OUTLINE: u16 = 42;
/// The bar's body and its left end.
pub const BODY: u16 = 39;
pub const BODY_END: u16 = 40;
/// What the last hit took.
pub const DRAIN: u16 = 41;
pub const FILL: u16 = 43;
/// A full bar, an empty pip under it, and a bar the last hit emptied.
pub const PIP: u16 = 44;
pub const PIP_EMPTY: u16 = 45;
pub const PIP_DRAIN: u16 = 46;
/// Every group the gauge draws.
pub const GROUPS: [u16; 9] = [
    BASE, OUTLINE, BODY, BODY_END, DRAIN, FILL, PIP, PIP_EMPTY, PIP_DRAIN,
];

/// Units in one bar.
pub const BAR: u32 = 200;
/// Pips shown at most: full bars past the one the gauge shows.
pub const PIPS: u32 = 16;
/// Units the whole gauge shows.
pub const MOST: u32 = BAR * (PIPS + 1);
/// Pixels from one pip to the next, leftwards.
const PIP_STEP: i32 = 13;
/// Levels the scale holds HP per bar for.
pub const LEVELS: usize = 99;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// HP per bar by enemy level: the mod table's `scan_bar1` to `scan_bar99`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scale {
    per_bar: Vec<u32>,
}

impl Scale {
    pub fn from_settings(settings: &BTreeMap<String, i64>) -> io::Result<Option<Self>> {
        let values: Vec<Option<i64>> = (1..=LEVELS)
            .map(|level| settings.get(&format!("scan_bar{level}")).copied())
            .collect();
        if values.iter().all(Option::is_none) {
            return Ok(None);
        }
        let per_bar = values
            .into_iter()
            .zip(1..)
            .map(|(value, level)| {
                value
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|&value| value > 0)
                    .ok_or_else(|| {
                        invalid(format!(
                            "kh2-combo `scan_bar{level}` must be given and above 0"
                        ))
                    })
            })
            .collect::<io::Result<_>>()?;
        Ok(Some(Self { per_bar }))
    }

    pub fn new(per_bar: Vec<u32>) -> io::Result<Self> {
        if per_bar.len() != LEVELS || per_bar.contains(&0) {
            return Err(invalid("the Scan scale needs 99 levels above 0"));
        }
        Ok(Self { per_bar })
    }

    /// HP per bar at `level` (levels past the table read its ends).
    pub fn per_bar(&self, level: u8) -> u32 {
        self.per_bar[usize::from(level.clamp(1, LEVELS as u8)) - 1]
    }

    /// The units `hp` of `max` shows at `level`, and the units of `max`. A
    /// living enemy shows at least one unit, and the whole gauge at most.
    pub fn units(&self, level: u8, hp: u32, max: u32) -> (u32, u32) {
        let max = max.max(1);
        let per_bar = u64::from(self.per_bar(level));
        let whole = (u64::from(max) * u64::from(BAR)).div_ceil(per_bar);
        let whole = whole.clamp(1, u64::from(MOST)) as u32;
        let now = if hp == 0 {
            0
        } else {
            (u64::from(hp.min(max)) * u64::from(whole))
                .div_ceil(u64::from(max))
                .clamp(1, u64::from(whole)) as u32
        };
        (now, whole)
    }
}

/// Full bars below the one `units` reaches into.
fn bars_below(units: u32) -> u32 {
    units.saturating_sub(1) / BAR
}

/// The gauge and the target it shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Gauge {
    pub target: Option<ActorId>,
    /// Units of the target's whole HP, of its HP now, and of its HP before
    /// the last hit (what the drain shows).
    pub max: u32,
    pub hp: u32,
    pub last: u32,
    pub drain: Clock,
    pub pip_drain: Clock,
}

impl Gauge {
    /// One Run showing `shown` (the target and its units now and in all),
    /// or nothing.
    pub fn step(
        &mut self,
        sequence: &Sequence,
        shown: Option<(ActorId, u32, u32)>,
    ) -> io::Result<()> {
        let Some((target, hp, max)) = shown else {
            *self = Self::default();
            return Ok(());
        };
        if self.target != Some(target) || self.max != max {
            *self = Self {
                target: Some(target),
                max,
                hp,
                last: hp,
                ..Self::default()
            };
        } else if hp < self.hp {
            self.last = self.hp;
            self.hp = hp;
            self.drain.set(sequence, DRAIN)?;
            if bars_below(hp) < bars_below(self.last) {
                self.pip_drain.set(sequence, PIP_DRAIN)?;
            }
        } else if hp > self.hp {
            self.hp = hp;
            self.last = hp;
        }
        for clock in [&mut self.drain, &mut self.pip_drain] {
            if clock.state != 0 {
                clock.step(sequence, 1.0)?;
            }
        }
        Ok(())
    }

    /// The gauge's quads in the HUD screen's pixels, in drawing order;
    /// nothing without a target.
    pub fn frame(&self, sequence: &Sequence) -> io::Result<Vec<Quad>> {
        let mut quads = Vec::new();
        if self.target.is_none() || self.max == 0 {
            return Ok(quads);
        }
        sequence.check_groups(&GROUPS)?;
        let anchor = sequence.place(BASE)?;
        let page = bars_below(self.max);
        let mut whole = self.max - page * BAR;
        let shown = bars_below(self.hp);
        let now = self.hp - shown * BAR;
        let before = bars_below(self.last);
        let mut last = self.last - before * BAR;
        if now > whole || page != shown {
            whole = BAR;
        }
        if before != shown {
            last = BAR;
        }
        let at = |units: u32| [(anchor[0] - units as i32) as f32, anchor[1] as f32];
        let scale = |units: u32| units as f32 / 100.0;
        let still = |group: u16, origin: [f32; 2], scale_x: f32, out: &mut Vec<Quad>| {
            let mut clock = Clock::default();
            clock.set(sequence, group)?;
            clock.quads(sequence, origin, scale_x, out)
        };
        if shown == page && shown != 0 {
            still(
                OUTLINE,
                [anchor[0] as f32, anchor[1] as f32],
                1.0,
                &mut quads,
            )?;
        }
        still(BODY, at(whole), scale(whole), &mut quads)?;
        still(BODY_END, at(whole), 1.0, &mut quads)?;
        if self.drain.state != 0 {
            self.drain
                .quads(sequence, at(last), scale(last), &mut quads)?;
        }
        if now > 0 {
            still(FILL, at(now), scale(now), &mut quads)?;
        }
        still(BASE, [0.0; 2], 1.0, &mut quads)?;
        for pip in 0..before.min(PIPS) {
            let origin = [(anchor[0] - pip as i32 * PIP_STEP) as f32, anchor[1] as f32];
            still(PIP_EMPTY, origin, 1.0, &mut quads)?;
            if pip < shown {
                still(PIP, origin, 1.0, &mut quads)?;
            } else if self.pip_drain.state != 0 {
                self.pip_drain.quads(sequence, origin, 1.0, &mut quads)?;
            }
        }
        quads.retain(|quad| quad.rect[0] != quad.rect[2] && quad.rect[1] != quad.rect[3]);
        Ok(quads)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(per_bar: u32) -> Scale {
        Scale::new(vec![per_bar; LEVELS]).unwrap()
    }

    #[test]
    fn hp_becomes_units_at_the_levels_hp_per_bar() {
        // 44,444 HP at 2,615 HP per bar fills all 17 bars, as 3,400 HP at
        // 200 a bar does.
        assert_eq!(scale(2615).units(99, 44_444, 44_444), (MOST, MOST));
        assert_eq!(scale(2700).units(99, 44_444, 44_444), (3293, 3293));
        // More than the gauge holds shows it whole, HP scaled into it.
        assert_eq!(scale(1000).units(75, 23_000, 46_000), (1700, MOST));
        // A living enemy shows at least a unit.
        assert_eq!(scale(1000).units(1, 1, 18), (1, 4));
        assert_eq!(scale(1000).units(1, 0, 18), (0, 4));
    }

    #[test]
    fn levels_outside_the_table_read_its_ends() {
        let mut per_bar: Vec<u32> = (1..=99).collect();
        per_bar[0] = 7;
        let scale = Scale::new(per_bar).unwrap();
        assert_eq!(scale.per_bar(0), 7);
        assert_eq!(scale.per_bar(200), 99);
        assert!(Scale::new(vec![1; 98]).is_err());
    }

    #[test]
    fn the_table_is_all_or_nothing() {
        let mut settings = BTreeMap::new();
        assert_eq!(Scale::from_settings(&settings).unwrap(), None);
        settings.insert("scan_bar1".to_owned(), 800);
        assert!(Scale::from_settings(&settings).is_err());
        for level in 2..=99 {
            settings.insert(format!("scan_bar{level}"), 800);
        }
        assert_eq!(
            Scale::from_settings(&settings).unwrap().unwrap().per_bar(5),
            800
        );
    }

    #[test]
    fn bars_below_count_whole_bars_under_the_top_one() {
        assert_eq!(bars_below(0), 0);
        assert_eq!(bars_below(200), 0);
        assert_eq!(bars_below(201), 1);
        assert_eq!(bars_below(MOST), PIPS);
    }
}
