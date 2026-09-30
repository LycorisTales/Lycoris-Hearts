use core::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockError {
    ZeroSampleRate,
    Overflow,
    ZeroTickRate,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroSampleRate => f.write_str("sample rate must be nonzero"),
            Self::Overflow => f.write_str("sample clock arithmetic overflowed"),
            Self::ZeroTickRate => f.write_str("tick rates must be nonzero"),
        }
    }
}

impl std::error::Error for ClockError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SampleClock {
    sample_rate: u32,
    position: u64,
}

impl SampleClock {
    pub fn try_new(sample_rate: u32) -> Result<Self, ClockError> {
        if sample_rate == 0 {
            return Err(ClockError::ZeroSampleRate);
        }
        Ok(Self {
            sample_rate,
            position: 0,
        })
    }

    pub fn advance(&mut self, frames: u64) -> Result<(), ClockError> {
        let next = self
            .position
            .checked_add(frames)
            .ok_or(ClockError::Overflow)?;
        self.position = next;
        Ok(())
    }

    pub fn seek(&mut self, position: u64) {
        self.position = position;
    }
    pub fn position(&self) -> u64 {
        self.position
    }
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
}

pub fn tick_to_sample(
    tick: u64,
    sample_rate: u32,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,
) -> Result<u64, ClockError> {
    if sample_rate == 0 {
        return Err(ClockError::ZeroSampleRate);
    }
    if tick_rate_numerator == 0 || tick_rate_denominator == 0 {
        return Err(ClockError::ZeroTickRate);
    }
    let product = (tick as u128)
        .checked_mul(sample_rate as u128)
        .and_then(|v| v.checked_mul(tick_rate_denominator as u128))
        .ok_or(ClockError::Overflow)?;
    let result = product / tick_rate_numerator as u128;
    u64::try_from(result).map_err(|_| ClockError::Overflow)
}

const fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let next = a % b;
        a = b;
        b = next;
    }
    a
}

/// The exact rational map between the 48 kHz media timeline and a device rate.
///
/// `up / down` is `target_rate / source_rate` in lowest terms, so 48000 -> 44100
/// is 147/160 and 48000 -> 96000 is 2/1. Every conversion below is integer, in
/// `u128`, so a run of any length maps timeline samples to device frames with no
/// accumulated error: this is what keeps [`crate::resample::RateConverter`] and
/// the device cursor on the same position for the whole session. It describes
/// counting only — it is not a speaker clock and not a device timestamp.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateRatio {
    up: u32,
    down: u32,
}

impl RateRatio {
    pub fn try_new(source_rate: u32, target_rate: u32) -> Result<Self, ClockError> {
        if source_rate == 0 || target_rate == 0 {
            return Err(ClockError::ZeroSampleRate);
        }
        let divisor = gcd(source_rate, target_rate);
        Ok(Self {
            up: target_rate / divisor,
            down: source_rate / divisor,
        })
    }

    /// Interpolation factor: the number of polyphase branches.
    pub fn up(self) -> u32 {
        self.up
    }
    /// Decimation factor.
    pub fn down(self) -> u32 {
        self.down
    }
    pub fn is_identity(self) -> bool {
        self.up == 1 && self.down == 1
    }

    /// Target frames producible from exactly `source_frames` source frames.
    ///
    /// Output `m` reads source index `floor(m * down / up)`, so `m` exists once
    /// `m * down < source_frames * up`; the count is therefore the ceiling of
    /// `source_frames * up / down`. 160 timeline frames give exactly 147 device
    /// frames at 44.1 kHz, and one 800-frame engine tick gives exactly 735.
    pub fn target_frames(self, source_frames: u64) -> Result<u64, ClockError> {
        let product = u128::from(source_frames)
            .checked_mul(u128::from(self.up))
            .ok_or(ClockError::Overflow)?;
        u64::try_from(product.div_ceil(u128::from(self.down))).map_err(|_| ClockError::Overflow)
    }

    /// Source frames the first `target_frames` target frames read.
    pub fn source_frames(self, target_frames: u64) -> Result<u64, ClockError> {
        let Some(last) = target_frames.checked_sub(1) else {
            return Ok(0);
        };
        Ok(self.source_at(last)? + 1)
    }

    /// The source index target frame `target_frame` is centred on, before the
    /// converter's own constant group delay is subtracted.
    pub fn source_at(self, target_frame: u64) -> Result<u64, ClockError> {
        let product = u128::from(target_frame)
            .checked_mul(u128::from(self.down))
            .ok_or(ClockError::Overflow)?;
        u64::try_from(product / u128::from(self.up)).map_err(|_| ClockError::Overflow)
    }
}
