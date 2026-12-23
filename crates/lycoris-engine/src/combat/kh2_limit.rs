//! Mod feature `kh2-combo`: the limit Jack runs alone. Its motion is a row
//! of the attack table the walk never picks; while it runs a time gauge
//! counts down, a prompt offers the motion again or the finish, hits pass
//! Jack by, and the motion's own windows carry him to the target.
//!
//! Distances are Jack's units; ticks are battle Runs. The carrying rules
//! run once every second Run, two ticks a time, as the combo rules' frames
//! do.
use std::{collections::BTreeMap, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Ticks one carrying frame lasts.
pub const FRAME: f32 = 2.0;

/// The limit's data from the mod table's `limit_*` keys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimitData {
    /// The attack-table row of the limit's motion.
    pub motion: u8,
    /// The command that starts it, and the repeat and finish commands its
    /// prompt offers.
    pub command: u16,
    pub repeat: u16,
    pub finish: u16,
    /// Repeats after which the prompt stops.
    pub repeats: u8,
    /// The time gauge's full value, in ticks at the normal drain.
    pub time: f32,
    /// MP the start spends (past zero starts MP Charge).
    pub cost: u8,
    /// The farthest a missing target is searched for.
    pub search: f32,
    /// Distance kept from the target's surface by the opening move.
    pub stand_off: f32,
    /// Within this of the target's surface the approach only matches
    /// heights.
    pub near: f32,
    /// Approach speed and height-matching speed limit, per tick.
    pub speed: f32,
    pub rise_speed: f32,
    /// Share of the velocity kept per frame while the rise window holds.
    pub rise_keep: f32,
    /// The motion tick of the opening move.
    pub snap: u16,
    /// Motion windows: the approach, the rise, and the gauge's pause.
    pub approach: (u16, u16),
    pub rise: (u16, u16),
    pub pause: (u16, u16),
}

impl LimitData {
    /// `None` when the table has no limit.
    pub fn from_settings(settings: &BTreeMap<String, i64>) -> io::Result<Option<Self>> {
        let Some(motion) = settings.get("limit_motion").copied() else {
            return Ok(None);
        };
        let get = |key: &str| {
            settings
                .get(key)
                .copied()
                .ok_or_else(|| invalid(format!("kh2-combo is missing `{key}`")))
        };
        let small = |key: &str| -> io::Result<u16> {
            u16::try_from(get(key)?).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
        };
        let milli = |key: &str| -> io::Result<f32> { Ok(get(key)? as f32 / 1000.0) };
        let window = |name: &str| -> io::Result<(u16, u16)> {
            Ok((
                small(&format!("limit_{name}_start"))?,
                small(&format!("limit_{name}_end"))?,
            ))
        };
        Ok(Some(Self {
            motion: u8::try_from(motion).map_err(|_| invalid("kh2-combo `limit_motion`"))?,
            command: small("limit_command")?,
            repeat: small("limit_repeat")?,
            finish: small("limit_finish")?,
            repeats: get("limit_repeats")?.clamp(0, 255) as u8,
            time: get("limit_time")? as f32,
            cost: get("limit_cost")?.clamp(0, 255) as u8,
            search: milli("limit_search")?,
            stand_off: milli("limit_stand_off")?,
            near: milli("limit_near")?,
            speed: milli("limit_speed")?,
            rise_speed: milli("limit_rise_speed")?,
            rise_keep: milli("limit_rise_keep")?,
            snap: small("limit_snap")?,
            approach: window("approach")?,
            rise: window("rise")?,
            pause: window("pause")?,
        }))
    }

    /// Whether the time gauge holds still at motion tick `tick`.
    pub fn paused(&self, tick: u16) -> bool {
        inside(self.pause, tick)
    }
}

fn inside((start, end): (u16, u16), tick: u16) -> bool {
    tick >= start && tick < end
}

/// What the menu shows for the limit command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitStatus {
    /// Not learned: the entry shows as unknown.
    Unknown,
    /// Learned, but it cannot start now (it runs, or MP Charge runs).
    Greyed,
    Usable,
}

/// The commands a running limit offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitPrompt {
    /// The repeat, on the reaction button, while a command could start now.
    pub repeat: Option<u16>,
    /// The finish, in place of the menu's limit entry.
    pub finish: u16,
}

/// What a carrying frame does, by the motion's windows at its tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carry {
    /// The opening move: face the target and close in to the stand-off.
    Snap,
    /// Fly at the target, or match heights when near.
    Approach,
    /// Match heights, keeping part of the velocity per frame.
    Rise,
    /// No window: the velocity decays by its kept share.
    Coast,
}

impl Carry {
    pub fn at(data: &LimitData, tick: u16, opening: bool) -> Self {
        if opening && tick == data.snap {
            Carry::Snap
        } else if inside(data.approach, tick) {
            Carry::Approach
        } else if inside(data.rise, tick) {
            Carry::Rise
        } else {
            Carry::Coast
        }
    }
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn scaled(v: [f32; 3], s: f32) -> [f32; 3] {
    v.map(|x| x * s)
}

/// A direction and speed per tick for the frame's move.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Drive {
    pub direction: [f32; 3],
    pub speed: f32,
}

impl Drive {
    /// `speed` along `toward`, unit length; none when `toward` is zero.
    pub fn along(toward: [f32; 3], speed: f32) -> Self {
        let l = length(toward);
        if l <= 0.0 {
            return Self::default();
        }
        Self {
            direction: scaled(toward, 1.0 / l),
            speed,
        }
    }

    /// The opening move: the distance to the target's surface less the
    /// stand-off, covered in one frame.
    pub fn snap(data: &LimitData, toward: [f32; 3], surface: f32) -> Self {
        Self::along(toward, (surface - data.stand_off) / FRAME)
    }

    /// The approach: `speed` per tick while farther than `near` (the rest in
    /// one frame when that is less), else none.
    pub fn approach(data: &LimitData, toward: [f32; 3], surface: f32) -> Option<Self> {
        if surface - data.near <= 0.0 {
            return None;
        }
        let speed = if surface - data.speed * FRAME < 0.0 {
            surface / FRAME
        } else {
            data.speed
        };
        Some(Self::along(toward, speed))
    }

    /// Height matching: straight up or down by the height difference in one
    /// frame, at most the rise speed per tick.
    pub fn rise(data: &LimitData, toward: [f32; 3]) -> Self {
        let dy = toward[1];
        let speed = (dy.abs() / FRAME).min(data.rise_speed);
        Self::along([0.0, dy, 0.0], speed)
    }

    /// The frame's velocity per tick: the drive's, mixed with the last
    /// velocity by `keep`; with no drive the last velocity times `keep`.
    pub fn velocity(self, last: [f32; 3], keep: f32) -> [f32; 3] {
        if self.speed > 0.0 {
            std::array::from_fn(|i| self.direction[i] * self.speed * (1.0 - keep) + last[i] * keep)
        } else {
            scaled(last, keep)
        }
    }
}

/// The time gauge: its value counts down by the drain rate each tick the
/// motion's pause window does not hold.
pub fn drain(time: f32, rate: f32, paused: bool) -> f32 {
    if paused { time } else { (time - rate).max(0.0) }
}

/// The colour the background turns while the limit runs, per channel in
/// 128ths (128 leaves a channel as it is).
pub const TINT_COLOUR: [u8; 3] = [128, 96, 96];
/// Ticks the background takes to turn to the tint, and to turn back once
/// the limit ends.
pub const TINT_TICKS: f32 = 30.0;

/// The background tint a limit puts on: a ramp toward its colour, turned
/// back to nothing when the limit ends. It outlives the limit while it
/// fades, and is gone once it reaches nothing.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Tint {
    /// The colour at full strength, per channel in 128ths.
    pub colour: [u8; 3],
    /// How far the background has turned toward the colour, 0..=1.
    pub value: f32,
    /// The change per tick; 0 once the ramp has reached its end.
    pub step: f32,
}

impl Tint {
    /// A tint turning from `from` to full `colour` over [`TINT_TICKS`].
    pub fn rise(colour: [u8; 3], from: f32) -> Self {
        let mut tint = Self {
            colour,
            value: from.clamp(0.0, 1.0),
            step: 0.0,
        };
        tint.ramp_to(1.0);
        tint
    }

    /// Turns back from wherever the tint is now to nothing, over the same
    /// span whatever that is.
    pub fn fade(&mut self) {
        self.ramp_to(0.0);
    }

    fn ramp_to(&mut self, end: f32) {
        self.step = (end - self.value) / TINT_TICKS;
    }

    /// One tick of the ramp, held to 0..=1. Answers whether anything is
    /// left of the tint.
    pub fn tick(&mut self) -> bool {
        if self.step != 0.0 {
            self.value += self.step;
            if self.value <= 0.0 {
                self.value = 0.0;
                self.step = 0.0;
            } else if self.value >= 1.0 {
                self.value = 1.0;
                self.step = 0.0;
            }
        }
        self.value != 0.0
    }

    /// The multiplier per channel now, in 128ths: each channel leans from
    /// 128 toward the colour by the value, in whole steps toward 128.
    pub fn bytes(&self) -> [u8; 3] {
        self.colour.map(|channel| {
            let lean = ((i32::from(channel) - 128) as f32 * self.value) as i32;
            (128 + lean).clamp(0, 255) as u8
        })
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from_le_bytes([
            self.colour[0],
            self.colour[1],
            self.colour[2],
            0,
        ]));
        fold(self.value.to_bits());
        fold(self.step.to_bits());
    }
}

/// Several tints over one background: each multiplies the others, in
/// 128ths.
pub fn tint_product(tints: impl IntoIterator<Item = [u8; 3]>) -> [u8; 3] {
    tints.into_iter().fold([128; 3], |product, tint| {
        std::array::from_fn(|i| ((u32::from(product[i]) * u32::from(tint[i])) >> 7).min(255) as u8)
    })
}

/// A running limit's state, on Jack's battle plugin.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Limit {
    /// The time gauge's value and its full value.
    pub time: f32,
    pub max: f32,
    /// Whether the control still offers its prompt; once it stops, the
    /// limit ends.
    pub offering: bool,
    /// Whether the limit still protects Jack (until it ends).
    pub live: bool,
    /// Repeats taken.
    pub repeats: u8,
    /// The carrying rules of the motion now playing.
    pub carry: Option<Carrying>,
}

/// The carrying rules' own state for one run of the motion.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Carrying {
    /// The enemy aimed at, by actor index.
    pub target: Option<u32>,
    /// The point last aimed at, and the distance to its surface last
    /// measured (Jack's units).
    pub point: [f32; 3],
    pub surface: f32,
    /// The velocity per tick and the share of it kept per frame.
    pub velocity: [f32; 3],
    pub keep: f32,
    /// The yaw Jack turns toward.
    pub wish: Option<f32>,
    /// Runs since the motion started; frames fall on even ones.
    pub runs: u32,
    /// The motion has been seen playing.
    pub seen: bool,
}

impl Limit {
    pub fn start(data: &LimitData) -> Self {
        Self {
            time: data.time,
            max: data.time,
            offering: true,
            live: true,
            repeats: 0,
            carry: None,
        }
    }

    /// The gauge's remaining share, 0..=1.
    pub fn remaining(&self) -> f32 {
        if self.max > 0.0 {
            (self.time / self.max).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The control's own test each frame: it goes on while the gauge has
    /// time and the prompt is offered.
    pub fn goes_on(&self) -> bool {
        self.time > 0.0 && self.offering
    }

    /// The repeat was taken: one more counted, and the prompt stops once
    /// the count reaches the data's repeats.
    pub fn repeat(&mut self, data: &LimitData) {
        self.repeats = self.repeats.saturating_add(1);
        if self.repeats >= data.repeats {
            self.offering = false;
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.time.to_bits());
        fold(self.max.to_bits());
        fold(u32::from(self.offering) | u32::from(self.live) << 1);
        fold(u32::from(self.repeats));
        if let Some(carry) = &self.carry {
            fold(carry.target.map_or(u32::MAX, |t| t));
            for v in carry.point.iter().chain(&carry.velocity) {
                fold(v.to_bits());
            }
            fold(carry.surface.to_bits());
            fold(carry.keep.to_bits());
            fold(carry.wish.map_or(u32::MAX, f32::to_bits));
            fold(carry.runs);
            fold(u32::from(carry.seen));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> LimitData {
        LimitData {
            motion: 3,
            command: 620,
            repeat: 621,
            finish: 628,
            repeats: 5,
            time: 180.0,
            cost: 255,
            search: 1000.0,
            stand_off: 120.0,
            near: 150.0,
            speed: 30.0,
            rise_speed: 20.0,
            rise_keep: 0.7,
            snap: 0,
            approach: (0, 134),
            rise: (160, 198),
            pause: (0, 120),
        }
    }

    #[test]
    fn the_table_keys_read_back() -> io::Result<()> {
        let mut settings = BTreeMap::new();
        assert_eq!(LimitData::from_settings(&settings)?, None);
        for (key, value) in [
            ("limit_motion", 3),
            ("limit_command", 620),
            ("limit_repeat", 621),
            ("limit_finish", 628),
            ("limit_repeats", 5),
            ("limit_time", 180),
            ("limit_cost", 255),
            ("limit_search", 1_000_000),
            ("limit_stand_off", 120_000),
            ("limit_near", 150_000),
            ("limit_speed", 30_000),
            ("limit_rise_speed", 20_000),
            ("limit_rise_keep", 700),
            ("limit_snap", 0),
            ("limit_approach_start", 0),
            ("limit_approach_end", 134),
            ("limit_rise_start", 160),
            ("limit_rise_end", 198),
            ("limit_pause_start", 0),
            ("limit_pause_end", 120),
        ] {
            settings.insert(key.to_owned(), value);
        }
        assert_eq!(LimitData::from_settings(&settings)?, Some(data()));
        Ok(())
    }

    #[test]
    fn the_gauge_pauses_in_its_window_and_stops_at_zero() {
        let d = data();
        let mut time = d.time;
        for tick in 0..222u16 {
            time = drain(time, 1.0, d.paused(tick));
        }
        assert_eq!(time, 78.0);
        assert_eq!(drain(0.5, 1.0, false), 0.0);
        assert_eq!(drain(10.0, 0.8, false), 9.2);
    }

    #[test]
    fn the_prompt_stops_after_the_repeats() {
        let d = data();
        let mut limit = Limit::start(&d);
        for _ in 0..4 {
            limit.repeat(&d);
            assert!(limit.goes_on());
        }
        limit.repeat(&d);
        assert!(!limit.goes_on());
        assert_eq!(Limit::start(&d).remaining(), 1.0);
    }

    /// Ticks `tint` `n` times; false once it is gone.
    fn run(tint: &mut Tint, n: u32) -> bool {
        (0..n).all(|_| tint.tick())
    }

    /// Ticks until the tint is gone, counting them.
    fn ticks_to_gone(tint: &mut Tint) -> u32 {
        (1..=100).find(|_| !tint.tick()).unwrap_or(u32::MAX)
    }

    #[test]
    fn the_tint_rises_over_its_span_and_holds() {
        let mut tint = Tint::rise(TINT_COLOUR, 0.0);
        assert_eq!(tint.bytes(), [128, 128, 128]);
        assert!(run(&mut tint, 15));
        assert!((tint.value - 0.5).abs() < 1e-5);
        assert!((112..=113).contains(&tint.bytes()[1]));
        assert_eq!(tint.bytes()[0], 128);
        assert!(run(&mut tint, 15));
        assert!(tint.value > 0.999);
        // The ramp ends at full within a tick of its span and holds there
        // while the limit runs.
        assert!(run(&mut tint, 500));
        assert_eq!((tint.value, tint.step), (1.0, 0.0));
        assert_eq!(tint.bytes(), TINT_COLOUR);
    }

    #[test]
    fn the_tint_fades_back_over_its_span_and_is_gone() {
        let mut tint = Tint::rise(TINT_COLOUR, 0.0);
        run(&mut tint, 40);
        tint.fade();
        assert!(run(&mut tint, 15));
        assert!((112..=113).contains(&tint.bytes()[2]));
        assert!((15..=16).contains(&ticks_to_gone(&mut tint)));
        assert_eq!(tint.bytes(), [128, 128, 128]);
    }

    #[test]
    fn an_early_end_fades_back_from_where_the_rise_got_to() {
        let mut tint = Tint::rise(TINT_COLOUR, 0.0);
        run(&mut tint, 10);
        let reached = tint.value;
        tint.fade();
        // The same span back, whatever the rise reached.
        assert!((tint.step + reached / TINT_TICKS).abs() < 1e-6);
        assert!((30..=31).contains(&ticks_to_gone(&mut tint)));
        // A new limit picks up from a tint still fading.
        let mut tint = Tint::rise(TINT_COLOUR, 0.0);
        run(&mut tint, 30);
        tint.fade();
        run(&mut tint, 10);
        let again = Tint::rise(TINT_COLOUR, tint.value);
        assert_eq!(again.value, tint.value);
        assert!(again.step > 0.0);
    }

    #[test]
    fn tints_multiply_in_128ths() {
        assert_eq!(tint_product([]), [128; 3]);
        assert_eq!(tint_product([[128, 96, 96]]), [128, 96, 96]);
        assert_eq!(tint_product([[128, 96, 96], [64, 64, 128]]), [64, 48, 96]);
    }

    #[test]
    fn the_windows_pick_the_carry() {
        let d = data();
        assert_eq!(Carry::at(&d, 0, true), Carry::Snap);
        assert_eq!(Carry::at(&d, 0, false), Carry::Approach);
        assert_eq!(Carry::at(&d, 140, false), Carry::Coast);
        assert_eq!(Carry::at(&d, 170, false), Carry::Rise);
    }

    #[test]
    fn the_moves_follow_the_frame_laws() {
        let d = data();
        // The opening move closes to the stand-off in one frame.
        let snap = Drive::snap(&d, [0.0, 0.0, 10.0], 520.0);
        assert_eq!(snap.direction, [0.0, 0.0, 1.0]);
        assert_eq!(snap.speed * FRAME, 400.0);
        // Far: full speed; just past near: the rest in one frame; near: none.
        assert_eq!(
            Drive::approach(&d, [3.0, 0.0, 4.0], 400.0).unwrap().speed,
            30.0
        );
        assert_eq!(
            Drive::approach(&d, [3.0, 0.0, 4.0], 155.0).unwrap().speed,
            30.0
        );
        assert!(Drive::approach(&d, [3.0, 0.0, 4.0], 150.0).is_none());
        let rise = Drive::rise(&d, [50.0, -30.0, 0.0]);
        assert_eq!(rise.direction, [0.0, -1.0, 0.0]);
        assert_eq!(rise.speed, 15.0);
        assert_eq!(Drive::rise(&d, [0.0, 100.0, 0.0]).speed, 20.0);
        // Keep mixes the drive with the last velocity; no drive decays.
        let v = rise.velocity([0.0, 0.0, 0.0], d.rise_keep);
        assert!((v[1] + 4.5).abs() < 1e-5);
        assert_eq!(
            Drive::default().velocity([10.0, 0.0, 0.0], 0.7),
            [7.0, 0.0, 0.0]
        );
    }
}
