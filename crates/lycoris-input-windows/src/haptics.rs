//! DualSense HD haptics: the PS2 two-motor request rendered as voice-coil audio.
//!
//! Over USB the DualSense is also a four-channel audio endpoint; channels 3/4
//! drive its left/right actuators. `native_haptics` streams this renderer to
//! it in WASAPI exclusive mode, which bypasses the shared mixer and its
//! endpoint volume (Windows ships that endpoint at 0%). Retail only ever asks for "large motor
//! 0..255, small motor on/off" (CVibPlayer), so this module models those two
//! eccentric-mass motors as waveforms instead of replaying the rumble bytes:
//! - the large (left) motor is a low body whose pitch rises with its speed;
//! - the small (right) motor is a fixed fast buzz.
//!
//! Amplitudes ramp per sample (no clicks), the oscillators keep phase across
//! changes, and silence is exact zero, so a stopped request leaves no hum.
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
/// flat out; the actuators are too weak below ~40 Hz to feel.
const LARGE_MIN_HZ: f32 = 45.0;
const LARGE_MAX_HZ: f32 = 95.0;
/// A second harmonic makes the low body readable on small voice coils.
const LARGE_HARMONIC: f32 = 0.35;
const SMALL_HZ: f32 = 180.0;
/// Each motor bleeds a little into the opposite actuator, as one shell shakes.
const CROSS_FEED: f32 = 0.35;
/// Amplitude ramp times: a motor spins up faster than it coasts down.
const ATTACK_SECONDS: f32 = 0.008;
const RELEASE_SECONDS: f32 = 0.040;

/// One retail request plus the user's strength, packed for an atomic handoff.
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
}

impl HapticSynth {
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(1) as f32;
        let step = |seconds: f32| 1.0 - (-1.0 / (seconds * rate)).exp();
        Self {
            rate,
            large_phase: 0.0,
            small_phase: 0.0,
            large_level: 0.0,
            small_level: 0.0,
            attack: step(ATTACK_SECONDS),
            release: step(RELEASE_SECONDS),
        }
    }

    fn approach(level: &mut f32, goal: f32, attack: f32, release: f32) {
        let coefficient = if goal > *level { attack } else { release };
        *level += (goal - *level) * coefficient;
        if goal == 0.0 && *level < 1.0e-3 {
            *level = 0.0;
        }
    }

    /// Render interleaved frames of `channels` samples into `output`.
    pub fn render(&mut self, target: HapticTarget, channels: usize, output: &mut [f32]) {
        let strength = target.strength.clamp(0.0, 2.0);
        let speed = f32::from(target.large) / 255.0;
        // A spinning mass's force grows with speed; keep the low end felt.
        let large_goal = if target.large == 0 {
            0.0
        } else {
            speed.powf(0.7) * 0.8 * strength
        };
        let small_goal = if target.small { 0.5 * strength } else { 0.0 };
        let large_hz = LARGE_MIN_HZ + (LARGE_MAX_HZ - LARGE_MIN_HZ) * speed;
        for frame in output.chunks_mut(channels.max(1)) {
            Self::approach(&mut self.large_level, large_goal, self.attack, self.release);
            Self::approach(&mut self.small_level, small_goal, self.attack, self.release);
            for sample in frame.iter_mut() {
                *sample = 0.0;
            }
            if self.large_level == 0.0 && self.small_level == 0.0 {
                continue;
            }
            let body = (self.large_phase * TAU).sin()
                + LARGE_HARMONIC * (self.large_phase * 2.0 * TAU).sin();
            let large = self.large_level * body / (1.0 + LARGE_HARMONIC);
            let small = self.small_level * (self.small_phase * TAU).sin();
            self.large_phase = (self.large_phase + large_hz / self.rate).fract();
            self.small_phase = (self.small_phase + SMALL_HZ / self.rate).fract();
            if frame.len() > RIGHT_ACTUATOR {
                frame[LEFT_ACTUATOR] = soft_clip(large + CROSS_FEED * small);
                frame[RIGHT_ACTUATOR] = soft_clip(small + CROSS_FEED * large);
            }
        }
    }
}

fn soft_clip(value: f32) -> f32 {
    value.tanh()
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
        let channel = |c: usize, b: &[f32]| b.chunks(4).map(|f| f[c]).collect::<Vec<_>>();
        assert!(
            channel(0, &buffer)
                .iter()
                .chain(&channel(1, &buffer))
                .all(|&v| v == 0.0)
        );
        let left = rms(channel(2, &buffer).into_iter().skip(2400));
        let right = rms(channel(3, &buffer).into_iter().skip(2400));
        assert!(left > 0.3 && right > 0.05 && right < left, "{left} {right}");
        // The first samples ramp in rather than jumping.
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

        for _ in 0..3 {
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
        assert!(rms(channel(2, &louder).into_iter().skip(2400)) > 0.45);
        assert!(louder.iter().all(|v| v.abs() <= 1.0));

        assert_eq!(HapticTarget::unpack(large.pack()), large);
    }
}
