//! DualSense HD haptics: the DualShock two-motor request rendered as voice-coil audio.
//!
//! Over USB the DualSense is also a four-channel audio endpoint; channels 3/4
//! drive its left/right actuators. `native_haptics` streams this renderer to
//! it in WASAPI exclusive mode, which bypasses the shared mixer and its
//! endpoint volume (Windows ships that endpoint at 0%). The game only asks for
//! "large motor 0..255, small motor on/off", so the two motors are modelled as
//! waveforms: the large (left) one a body whose pitch rises with its speed,
//! the small (right) one a fixed fast buzz. A voice coil cannot shake a mass
//! the way a spinning weight does, so each start or sharp rise of a motor also
//! fires a short decaying hit, which the actuators render crisply. Amplitudes
//! ramp per sample (no clicks), the oscillators keep phase across changes, and
//! silence is exact zero, so a stopped request leaves no hum.
use std::{
    f32::consts::TAU,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// Four interleaved channels; the actuators are the last two.
pub const HAPTIC_CHANNELS: usize = 4;
const LEFT_ACTUATOR: usize = 2;
const RIGHT_ACTUATOR: usize = 3;

/// The large motor's body runs from LARGE_MIN_HZ at a crawl to LARGE_MAX_HZ
/// flat out; lower than this the actuators barely move.
const LARGE_MIN_HZ: f32 = 55.0;
const LARGE_MAX_HZ: f32 = 110.0;
/// A second harmonic makes the low body readable on small voice coils.
const LARGE_HARMONIC: f32 = 0.35;
const SMALL_HZ: f32 = 180.0;
/// How far a fully one-sided source quietens the far actuator.
const BALANCE_DEPTH: f32 = 0.6;
/// Full-speed body level and the small motor's level, before strength.
const LARGE_LEVEL: f32 = 1.0;
const SMALL_LEVEL: f32 = 0.6;
/// A rise of at least this many large-motor steps between requests is a hit.
const ONSET_STEP: u8 = 32;
/// The hits: a decaying sine per motor, the large one a thump, the small one
/// a tick.
const LARGE_HIT_HZ: f32 = 80.0;
const LARGE_HIT_SECONDS: f32 = 0.018;
const SMALL_HIT_HZ: f32 = 230.0;
const SMALL_HIT_SECONDS: f32 = 0.008;
/// Output stays linear up to this level and bends softly into ±1 above it.
const KNEE: f32 = 0.8;

/// What kind of game sequence drives the motors; each has its own feel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HapticProfile {
    /// No sequence information, such as the Settings preview.
    #[default]
    Plain,
    /// A character's action: crisp hits, quick stops, a brighter body.
    Character,
    /// The map itself: a slow rolling swell felt through the whole pad.
    Background,
    /// An event script: softer hits than an action.
    Script,
    /// A fixed direct buzz: one crisp hit.
    Direct,
}

/// The shaping one profile applies.
struct Shape {
    /// Onset hit level multiplier.
    hit: f32,
    /// Large body pitch multiplier.
    pitch: f32,
    attack_seconds: f32,
    release_seconds: f32,
    /// Slow amplitude swell: depth and rate.
    swell: f32,
    swell_hz: f32,
    /// How much each motor bleeds into the opposite actuator.
    cross_feed: f32,
}

impl HapticProfile {
    const ALL: [Self; 5] = [
        Self::Plain,
        Self::Character,
        Self::Background,
        Self::Script,
        Self::Direct,
    ];
    fn shape(self) -> Shape {
        let plain = Shape {
            hit: 0.8,
            pitch: 1.0,
            attack_seconds: 0.006,
            release_seconds: 0.040,
            swell: 0.0,
            swell_hz: 0.0,
            cross_feed: 0.35,
        };
        match self {
            Self::Plain => plain,
            Self::Character => Shape {
                hit: 1.0,
                pitch: 1.15,
                attack_seconds: 0.004,
                release_seconds: 0.030,
                ..plain
            },
            Self::Background => Shape {
                hit: 0.0,
                pitch: 0.85,
                attack_seconds: 0.060,
                release_seconds: 0.150,
                swell: 0.35,
                swell_hz: 3.5,
                cross_feed: 0.8,
            },
            Self::Script => Shape { hit: 0.6, ..plain },
            Self::Direct => Shape {
                hit: 1.0,
                attack_seconds: 0.004,
                release_seconds: 0.030,
                ..plain
            },
        }
    }
    fn index(self) -> u32 {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0) as u32
    }
}

/// One game request plus the user's strength, packed for an atomic handoff.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HapticTarget {
    pub large: u8,
    pub small: bool,
    /// 0.0..=2.0 multiplier from Settings.
    pub strength: f32,
    pub profile: HapticProfile,
    /// -1.0 fully left ..= 1.0 fully right.
    pub balance: f32,
}

impl HapticTarget {
    fn pack(self) -> u32 {
        let strength = (self.strength.clamp(0.0, 2.0) * 100.0).round() as u32;
        let balance = (self.balance.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8;
        u32::from(self.large)
            | (u32::from(self.small) << 8)
            | (self.profile.index() << 9)
            | (strength << 12)
            | (u32::from(balance) << 24)
    }
    fn unpack(word: u32) -> Self {
        Self {
            large: word as u8,
            small: word & 0x100 != 0,
            profile: HapticProfile::ALL
                .get(((word >> 9) & 7) as usize)
                .copied()
                .unwrap_or_default(),
            strength: ((word >> 12) & 0xff) as f32 / 100.0,
            balance: f32::from((word >> 24) as u8 as i8) / 127.0,
        }
    }
}

/// A short decaying sine started by a motor onset.
#[derive(Debug, Clone, Copy, Default)]
struct Hit {
    level: f32,
    phase: f32,
}

impl Hit {
    fn start(&mut self, level: f32) {
        // From phase zero, so the first excursion is the strongest one.
        self.level = self.level.max(level);
        self.phase = 0.0;
    }
    fn next(&mut self, hz: f32, decay: f32, rate: f32) -> f32 {
        if self.level == 0.0 {
            return 0.0;
        }
        let value = self.level * (self.phase * TAU).sin();
        self.phase = (self.phase + hz / rate).fract();
        self.level *= decay;
        if self.level < 1.0e-3 {
            self.level = 0.0;
        }
        value
    }
}

/// The per-sample renderer. It owns no device, so it is fully testable.
#[derive(Debug, Clone)]
pub struct HapticSynth {
    rate: f32,
    large_phase: f32,
    small_phase: f32,
    large_level: f32,
    small_level: f32,
    swell_phase: f32,
    previous: HapticTarget,
    large_hit: Hit,
    small_hit: Hit,
    large_hit_decay: f32,
    small_hit_decay: f32,
    sound: SoundFeel,
}

impl HapticSynth {
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(1) as f32;
        let decay = |seconds: f32| (-1.0 / (seconds * rate)).exp();
        Self {
            rate,
            large_phase: 0.0,
            small_phase: 0.0,
            large_level: 0.0,
            small_level: 0.0,
            swell_phase: 0.0,
            previous: HapticTarget::default(),
            large_hit: Hit::default(),
            small_hit: Hit::default(),
            large_hit_decay: decay(LARGE_HIT_SECONDS),
            small_hit_decay: decay(SMALL_HIT_SECONDS),
            sound: SoundFeel::new(rate),
        }
    }

    fn approach(level: &mut f32, goal: f32, attack: f32, release: f32) {
        let coefficient = if goal > *level { attack } else { release };
        *level += (goal - *level) * coefficient;
        if goal == 0.0 && *level < 1.0e-3 {
            *level = 0.0;
        }
    }

    /// Start the hits a changed request earns.
    fn onsets(&mut self, target: HapticTarget, level: f32) {
        let rise = target.large.saturating_sub(self.previous.large);
        if level > 0.0 && target.large != 0 && (self.previous.large == 0 || rise >= ONSET_STEP) {
            let size = (f32::from(rise) / 255.0).sqrt();
            self.large_hit.start((0.4 + 0.6 * size) * level);
        }
        if level > 0.0 && target.small && !self.previous.small {
            self.small_hit.start(0.7 * level);
        }
        self.previous = target;
    }

    /// Render interleaved frames of `channels` samples into `output`. `sound`
    /// is the game's world-sound share for the same frames, left and right;
    /// missing frames are silence.
    pub fn render(
        &mut self,
        target: HapticTarget,
        sound: &[[f32; 2]],
        channels: usize,
        output: &mut [f32],
    ) {
        let strength = target.strength.clamp(0.0, 2.0);
        let shape = target.profile.shape();
        self.onsets(target, shape.hit * strength);
        let step = |seconds: f32| 1.0 - (-1.0 / (seconds * self.rate)).exp();
        let (attack, release) = (step(shape.attack_seconds), step(shape.release_seconds));
        let balance = target.balance.clamp(-1.0, 1.0);
        let left_weight = 1.0 - BALANCE_DEPTH * balance.max(0.0);
        let right_weight = 1.0 - BALANCE_DEPTH * (-balance).max(0.0);
        let speed = f32::from(target.large) / 255.0;
        // A spinning mass's force grows with speed; keep the low end felt.
        let large_goal = if target.large == 0 {
            0.0
        } else {
            speed.powf(0.6) * LARGE_LEVEL * strength
        };
        let small_goal = if target.small {
            SMALL_LEVEL * strength
        } else {
            0.0
        };
        let large_hz = (LARGE_MIN_HZ + (LARGE_MAX_HZ - LARGE_MIN_HZ) * speed) * shape.pitch;
        for (index, frame) in output.chunks_mut(channels.max(1)).enumerate() {
            Self::approach(&mut self.large_level, large_goal, attack, release);
            Self::approach(&mut self.small_level, small_goal, attack, release);
            for sample in frame.iter_mut() {
                *sample = 0.0;
            }
            let felt = self
                .sound
                .next(sound.get(index).copied().unwrap_or_default(), strength);
            let thump = self
                .large_hit
                .next(LARGE_HIT_HZ, self.large_hit_decay, self.rate);
            let tick = self
                .small_hit
                .next(SMALL_HIT_HZ, self.small_hit_decay, self.rate);
            if self.large_level == 0.0 && self.small_level == 0.0 && thump == 0.0 && tick == 0.0 {
                if frame.len() > RIGHT_ACTUATOR {
                    frame[LEFT_ACTUATOR] = soft_clip(felt[0]);
                    frame[RIGHT_ACTUATOR] = soft_clip(felt[1]);
                }
                continue;
            }
            let body = (self.large_phase * TAU).sin()
                + LARGE_HARMONIC * (self.large_phase * 2.0 * TAU).sin();
            // The swell dips the body and never lifts it past its level.
            let swell = 1.0 - shape.swell * 0.5 * (1.0 - (self.swell_phase * TAU).cos());
            let large = self.large_level * swell * body / (1.0 + LARGE_HARMONIC) + thump;
            let small = self.small_level * (self.small_phase * TAU).sin() + tick;
            self.large_phase = (self.large_phase + large_hz / self.rate).fract();
            self.small_phase = (self.small_phase + SMALL_HZ / self.rate).fract();
            self.swell_phase = (self.swell_phase + shape.swell_hz / self.rate).fract();
            if frame.len() > RIGHT_ACTUATOR {
                frame[LEFT_ACTUATOR] =
                    soft_clip(left_weight * (large + shape.cross_feed * small) + felt[0]);
                frame[RIGHT_ACTUATOR] =
                    soft_clip(right_weight * (small + shape.cross_feed * large) + felt[1]);
            }
        }
    }
}

/// A second-order filter section (RBJ cookbook), direct form I.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
}

impl Biquad {
    fn new(rate: f32, hz: f32, high_pass: bool) -> Self {
        let w = TAU * hz / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / std::f32::consts::SQRT_2;
        let a0 = 1.0 + alpha;
        let b = if high_pass {
            [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0]
        } else {
            [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0]
        };
        Self {
            b: b.map(|value| value / a0),
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            ..Self::default()
        }
    }
    fn next(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// World sounds below this are rumble the actuators cannot move, above it
/// buzz they would play out loud.
const SOUND_LOW_HZ: f32 = 40.0;
const SOUND_HIGH_HZ: f32 = 250.0;
/// Make-up gain from the game's sound level to the actuators.
const SOUND_GAIN: f32 = 2.5;
/// Steady sound is felt at SOUND_BASE; a fresh onset adds up to SOUND_ONSET.
const SOUND_BASE: f32 = 0.35;
const SOUND_ONSET: f32 = 1.0;
/// Fast and slow envelope followers; their gap marks an onset.
const FAST_ATTACK_SECONDS: f32 = 0.001;
const FAST_RELEASE_SECONDS: f32 = 0.025;
const SLOW_ATTACK_SECONDS: f32 = 0.060;
const SLOW_RELEASE_SECONDS: f32 = 0.250;

/// One side of the world-sound share, band-limited and onset-weighted.
#[derive(Debug, Clone, Copy)]
struct SoundSide {
    high_pass: Biquad,
    low_pass: Biquad,
    fast: f32,
    slow: f32,
}

#[derive(Debug, Clone, Copy)]
struct SoundFeel {
    sides: [SoundSide; 2],
    fast: [f32; 2],
    slow: [f32; 2],
}

impl SoundFeel {
    fn new(rate: f32) -> Self {
        let step = |seconds: f32| 1.0 - (-1.0 / (seconds * rate)).exp();
        let side = SoundSide {
            high_pass: Biquad::new(rate, SOUND_LOW_HZ, true),
            low_pass: Biquad::new(rate, SOUND_HIGH_HZ, false),
            fast: 0.0,
            slow: 0.0,
        };
        Self {
            sides: [side; 2],
            fast: [step(FAST_ATTACK_SECONDS), step(FAST_RELEASE_SECONDS)],
            slow: [step(SLOW_ATTACK_SECONDS), step(SLOW_RELEASE_SECONDS)],
        }
    }
    fn next(&mut self, input: [f32; 2], strength: f32) -> [f32; 2] {
        let (fast, slow) = (self.fast, self.slow);
        let follow = |level: &mut f32, value: f32, [attack, release]: [f32; 2]| {
            let coefficient = if value > *level { attack } else { release };
            *level += (value - *level) * coefficient;
        };
        let mut out = [0.0; 2];
        for (side, (value, out)) in self.sides.iter_mut().zip(input.iter().zip(&mut out)) {
            let band = side.low_pass.next(side.high_pass.next(*value));
            follow(&mut side.fast, band.abs(), fast);
            follow(&mut side.slow, band.abs(), slow);
            let onset = if side.fast > 1.0e-6 {
                ((side.fast - side.slow) / side.fast).max(0.0)
            } else {
                0.0
            };
            *out = band * SOUND_GAIN * strength * (SOUND_BASE + SOUND_ONSET * onset);
        }
        out
    }
}

/// Linear below the knee, then a tanh bend that never passes ±1.
fn soft_clip(value: f32) -> f32 {
    let magnitude = value.abs();
    if magnitude <= KNEE {
        return value;
    }
    let headroom = 1.0 - KNEE;
    value.signum() * (KNEE + headroom * ((magnitude - KNEE) / headroom).tanh())
}

/// Fills a period with the game's world-sound share: the frames, their rate,
/// and how many frames from now the first of them reaches the actuators.
pub type SoundSource = Box<dyn FnMut(&mut [[f32; 2]], u32, u32) + Send>;

/// Shared request word; the app writes it, the audio callback reads it.
#[derive(Debug, Clone, Default)]
pub struct HapticControl(Arc<AtomicU32>);

impl HapticControl {
    pub fn set(&self, target: HapticTarget) {
        self.0.store(target.pack(), Ordering::Release);
    }
    #[must_use]
    pub fn get(&self) -> HapticTarget {
        HapticTarget::unpack(self.0.load(Ordering::Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: impl Iterator<Item = f32>) -> f32 {
        let (sum, count) = samples.fold((0.0, 0usize), |(s, n), v| (s + v * v, n + 1));
        (sum / count.max(1) as f32).sqrt()
    }

    fn channel(c: usize, b: &[f32]) -> Vec<f32> {
        b.chunks(4).map(|f| f[c]).collect()
    }

    #[test]
    fn motors_drive_their_own_actuator_ramp_without_clicks_and_stop_to_exact_zero() {
        let mut synth = HapticSynth::new(48_000);
        let mut buffer = vec![0.0; 4 * 4800];
        let large = HapticTarget {
            large: 200,
            small: false,
            strength: 1.0,
            ..HapticTarget::default()
        };
        synth.render(large, &[], 4, &mut buffer);
        assert!(
            channel(0, &buffer)
                .iter()
                .chain(&channel(1, &buffer))
                .all(|&v| v == 0.0)
        );
        let left = rms(channel(2, &buffer).into_iter().skip(2400));
        let right = rms(channel(3, &buffer).into_iter().skip(2400));
        assert!(left > 0.4 && right > 0.05 && right < left, "{left} {right}");
        // The hit starts from zero rather than jumping.
        assert!(buffer[2].abs() < 0.01);

        let small = HapticTarget {
            large: 0,
            small: true,
            strength: 1.0,
            ..HapticTarget::default()
        };
        synth.render(small, &[], 4, &mut buffer);
        let left = rms(channel(2, &buffer).into_iter().skip(2400));
        let right = rms(channel(3, &buffer).into_iter().skip(2400));
        assert!(right > left, "small motor sits on the right actuator");

        for _ in 0..4 {
            synth.render(HapticTarget::default(), &[], 4, &mut buffer);
        }
        assert!(
            buffer[4 * 2400..].iter().all(|&v| v == 0.0),
            "stop decays to exact zero"
        );

        let doubled = HapticTarget {
            strength: 2.0,
            ..large
        };
        let mut strong = HapticSynth::new(48_000);
        let mut louder = vec![0.0; 4 * 4800];
        strong.render(doubled, &[], 4, &mut louder);
        assert!(rms(channel(2, &louder).into_iter().skip(2400)) > 0.6);
        assert!(louder.iter().all(|v| v.abs() <= 1.0));

        assert_eq!(HapticTarget::unpack(large.pack()), large);
    }

    #[test]
    fn a_motor_start_hits_harder_than_the_steady_body() {
        let target = HapticTarget {
            large: 160,
            small: false,
            strength: 1.0,
            profile: HapticProfile::Character,
            ..HapticTarget::default()
        };
        let mut synth = HapticSynth::new(48_000);
        let mut start = vec![0.0; 4 * 480];
        synth.render(target, &[], 4, &mut start);
        let mut steady = vec![0.0; 4 * 480];
        for _ in 0..10 {
            synth.render(target, &[], 4, &mut steady);
        }
        assert!(peak(2, &start) > peak(2, &steady) * 1.15);
        // An unchanged request fires no new hit.
        let mut again = vec![0.0; 4 * 480];
        synth.render(target, &[], 4, &mut again);
        assert!(peak(2, &again) <= peak(2, &steady) * 1.05);

        // The map's own rumble swells in without a hit.
        let background = HapticTarget {
            profile: HapticProfile::Background,
            ..target
        };
        let mut synth = HapticSynth::new(48_000);
        let mut start = vec![0.0; 4 * 480];
        synth.render(background, &[], 4, &mut start);
        assert!(peak(2, &start) < peak(2, &steady) * 0.5);
    }

    #[test]
    fn balance_leans_toward_the_source_side_and_packs_with_the_profile() {
        let target = HapticTarget {
            large: 200,
            small: true,
            strength: 1.5,
            profile: HapticProfile::Script,
            balance: -1.0,
        };
        let unpacked = HapticTarget::unpack(target.pack());
        assert_eq!(unpacked.profile, HapticProfile::Script);
        assert_eq!(unpacked.balance, -1.0);
        assert_eq!(unpacked.strength, 1.5);
        let mut synth = HapticSynth::new(48_000);
        let mut buffer = vec![0.0; 4 * 4800];
        synth.render(target, &[], 4, &mut buffer);
        let left = rms(channel(2, &buffer).into_iter().skip(2400));
        let right = rms(channel(3, &buffer).into_iter().skip(2400));
        assert!(left > right * 1.5, "{left} {right}");
    }

    fn peak(c: usize, b: &[f32]) -> f32 {
        channel(c, b).iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    #[test]
    fn world_sound_onsets_are_felt_on_their_side_and_steady_sound_less() {
        // A 100 Hz tone on the left that starts abruptly, and a 2 kHz one on
        // the right the band leaves out.
        let tone = |hz: f32, i: usize| 0.3 * (TAU * hz * i as f32 / 48_000.0).sin();
        let sound: Vec<[f32; 2]> = (0..9600)
            .map(|i| [tone(100.0, i), tone(2000.0, i)])
            .collect();
        let mut synth = HapticSynth::new(48_000);
        let mut buffer = vec![0.0; 4 * 9600];
        let target = HapticTarget {
            strength: 1.0,
            ..HapticTarget::default()
        };
        synth.render(target, &sound, 4, &mut buffer);
        let left = channel(2, &buffer);
        let right = channel(3, &buffer);
        let onset = rms(left[..1200].iter().copied());
        let steady = rms(left[7200..].iter().copied());
        assert!(onset > steady * 1.5, "{onset} {steady}");
        assert!(steady > 0.05, "{steady}");
        assert!(rms(right[7200..].iter().copied()) < steady * 0.2);
        assert!(buffer.iter().all(|v| v.abs() <= 1.0));
    }
}
