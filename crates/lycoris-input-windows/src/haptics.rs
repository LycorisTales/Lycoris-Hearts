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
/// Each motor bleeds a little into the opposite actuator, as one shell shakes.
const CROSS_FEED: f32 = 0.35;
/// Amplitude ramp times: a motor spins up faster than it coasts down.
const ATTACK_SECONDS: f32 = 0.006;
const RELEASE_SECONDS: f32 = 0.040;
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

/// One game request plus the user's strength, packed for an atomic handoff.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HapticTarget {
    pub large: u8,
    pub small: bool,
    /// 0.0..=2.0 multiplier from Settings.
    pub strength: f32,
}

impl HapticTarget {
    fn pack(self) -> u32 {
        let strength = (self.strength.clamp(0.0, 2.0) * 100.0).round() as u32;
        u32::from(self.large) | (u32::from(self.small) << 8) | (strength << 16)
    }
    fn unpack(word: u32) -> Self {
        Self {
            large: word as u8,
            small: word & 0x100 != 0,
            strength: ((word >> 16) & 0xffff) as f32 / 100.0,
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
    attack: f32,
    release: f32,
    previous: HapticTarget,
    large_hit: Hit,
    small_hit: Hit,
    large_hit_decay: f32,
    small_hit_decay: f32,
}

impl HapticSynth {
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(1) as f32;
        let step = |seconds: f32| 1.0 - (-1.0 / (seconds * rate)).exp();
        let decay = |seconds: f32| (-1.0 / (seconds * rate)).exp();
        Self {
            rate,
            large_phase: 0.0,
            small_phase: 0.0,
            large_level: 0.0,
            small_level: 0.0,
            attack: step(ATTACK_SECONDS),
            release: step(RELEASE_SECONDS),
            previous: HapticTarget::default(),
            large_hit: Hit::default(),
            small_hit: Hit::default(),
            large_hit_decay: decay(LARGE_HIT_SECONDS),
            small_hit_decay: decay(SMALL_HIT_SECONDS),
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
    fn onsets(&mut self, target: HapticTarget, strength: f32) {
        let rise = target.large.saturating_sub(self.previous.large);
        if target.large != 0 && (self.previous.large == 0 || rise >= ONSET_STEP) {
            let size = (f32::from(rise) / 255.0).sqrt();
            self.large_hit.start((0.4 + 0.6 * size) * strength);
        }
        if target.small && !self.previous.small {
            self.small_hit.start(0.7 * strength);
        }
        self.previous = target;
    }

    /// Render interleaved frames of `channels` samples into `output`.
    pub fn render(&mut self, target: HapticTarget, channels: usize, output: &mut [f32]) {
        let strength = target.strength.clamp(0.0, 2.0);
        self.onsets(target, strength);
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
        let large_hz = LARGE_MIN_HZ + (LARGE_MAX_HZ - LARGE_MIN_HZ) * speed;
        for frame in output.chunks_mut(channels.max(1)) {
            Self::approach(&mut self.large_level, large_goal, self.attack, self.release);
            Self::approach(&mut self.small_level, small_goal, self.attack, self.release);
            for sample in frame.iter_mut() {
                *sample = 0.0;
            }
            let thump = self
                .large_hit
                .next(LARGE_HIT_HZ, self.large_hit_decay, self.rate);
            let tick = self
                .small_hit
                .next(SMALL_HIT_HZ, self.small_hit_decay, self.rate);
            if self.large_level == 0.0 && self.small_level == 0.0 && thump == 0.0 && tick == 0.0 {
                continue;
            }
            let body = (self.large_phase * TAU).sin()
                + LARGE_HARMONIC * (self.large_phase * 2.0 * TAU).sin();
            let large = self.large_level * body / (1.0 + LARGE_HARMONIC) + thump;
            let small = self.small_level * (self.small_phase * TAU).sin() + tick;
            self.large_phase = (self.large_phase + large_hz / self.rate).fract();
            self.small_phase = (self.small_phase + SMALL_HZ / self.rate).fract();
            if frame.len() > RIGHT_ACTUATOR {
                frame[LEFT_ACTUATOR] = soft_clip(large + CROSS_FEED * small);
                frame[RIGHT_ACTUATOR] = soft_clip(small + CROSS_FEED * large);
            }
        }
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
        };
        synth.render(large, 4, &mut buffer);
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
        };
        synth.render(small, 4, &mut buffer);
        let left = rms(channel(2, &buffer).into_iter().skip(2400));
        let right = rms(channel(3, &buffer).into_iter().skip(2400));
        assert!(right > left, "small motor sits on the right actuator");

        for _ in 0..4 {
            synth.render(HapticTarget::default(), 4, &mut buffer);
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
        strong.render(doubled, 4, &mut louder);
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
        };
        let mut synth = HapticSynth::new(48_000);
        let mut start = vec![0.0; 4 * 480];
        synth.render(target, 4, &mut start);
        let mut steady = vec![0.0; 4 * 480];
        for _ in 0..10 {
            synth.render(target, 4, &mut steady);
        }
        let peak = |b: &[f32]| channel(2, b).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak(&start) > peak(&steady) * 1.2);
        // An unchanged request fires no new hit.
        let mut again = vec![0.0; 4 * 480];
        synth.render(target, 4, &mut again);
        assert!(peak(&again) <= peak(&steady) * 1.05);
    }
}
