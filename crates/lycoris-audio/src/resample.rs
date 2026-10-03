//! Timeline-to-device sample-rate conversion, off the callback.
//!
//! The media timeline renders at 48 kHz ([`crate::timeline`]); a device offers
//! its own sample rate. Conversion runs on the worker; the callback never resamples.
//! [`RateConverter::convert`] takes caller-owned input and output storage,
//! allocates nothing, reads no file, logs nothing and blocks on nothing, so it
//! runs on the same bounded worker that renders the timeline, in the same
//! per-tick blocks, and the device callback still only drains finished PCM.
//!
//! # Design
//!
//! A windowed-sinc polyphase rational resampler. [`RateRatio`] reduces
//! `device_rate / 48000` to `up / down` in lowest terms (147/160 for 44.1 kHz,
//! 2/1 for 96 kHz, 1/1 for 48 kHz). Conceptually the input is upsampled by
//! `up`, low-pass filtered and decimated by `down`; the polyphase form skips
//! the zero-stuffed samples, so output frame `m` is
//!
//! ```text
//! y[m] = sum(t in 0..TAPS) h[p + t*up] * x[q - t],
//!        p = (m * down) mod up,  q = (m * down) div up
//! ```
//!
//! `p` and `q` are maintained as integers, never as an accumulated float, which
//! is what makes the position bookkeeping in [`crate::clock::RateRatio`] exact
//! for a session of any length.
//!
//! The prototype `h` is `up * TAPS_PER_PHASE` long, an ideal low-pass at
//! `min(input, output)` Nyquist times a Kaiser window (`beta = 9.0`), stored
//! with its first entry forced to zero so the kernel that is actually used is
//! odd-length and exactly symmetric about `up * TAPS_PER_PHASE / 2`. Its group
//! delay is therefore exactly `TAPS_PER_PHASE / 2` timeline frames — an
//! integer, not a rational — and [`RateConverter::group_delay_frames`] reports
//! it so a device cursor can be mapped back to a timeline sample.
//!
//! Each phase is normalised to unit DC gain. Two consequences are load-bearing:
//!
//! * **48 kHz -> 48 kHz is bit-exact.** `up == down == 1` short-circuits to a
//!   copy; no sample goes near a float.
//! * **Integer upsampling has a pass-through phase.** When `down == 1` the
//!   cutoff is exactly the input Nyquist, so the sinc is exactly zero at every
//!   nonzero multiple of `up` (computed from the integer ratio, so the zero is
//!   exact, not 1e-17). Phase 0 is a single unit tap and is copied rather than
//!   convolved, so 48 kHz -> 96 kHz reproduces every input sample bit-exactly
//!   at the even output frames and interpolates only the odd ones.
//!
//! Quality is stated, not assumed: `tests/resample.rs` measures passband
//! flatness, stopband rejection and the frequency of a converted sine.
//!
//! # Determinism
//!
//! The coefficient table is built once, in [`RateConverter::try_new`], from a
//! closed form over `f64`; conversion is a fixed-order `f32` multiply-add per
//! tap and a round-half-away-from-zero to `i16` with a counted clamp. On one
//! host the same input gives bit-identical output regardless of how the caller
//! splits it into blocks (`tests/resample.rs` proves the split invariance).
//! Across hosts the table depends on the platform's `sin` and `exp`; this is a
//! deterministic converter, not a bit-exact cross-platform one, and no claim is
//! made that it reproduces any console behaviour — the console had none.
use crate::clock::{ClockError, RateRatio};
use crate::transport::StereoFrame;
use core::fmt;

/// Taps per polyphase branch. Even, and a power of two so the input history is
/// a masked ring. 128 taps keep the measured 48 kHz -> 44.1 kHz response inside
/// 0.01 dB to 21 kHz and put every alias image below -58 dB from 23 kHz
/// (`tests/resample.rs`), at 128 multiply-adds per output frame per channel on
/// the worker.
pub const TAPS_PER_PHASE: usize = 128;

/// Kaiser window parameter of the prototype low-pass.
const KAISER_BETA: f64 = 9.0;

/// Branch limit. Every rate a Windows shared-mode endpoint offers reduces well
/// inside this (44.1/88.2/176.4 kHz give 147 branches, 96 kHz gives 2), and a
/// rate that does not is refused with its branch count rather than silently
/// converted at a lower quality or with an interpolated phase.
pub const MAX_PHASES: u32 = 1024;

pub const MIN_DEVICE_RATE: u32 = 8_000;
pub const MAX_DEVICE_RATE: u32 = 384_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateError {
    ZeroRate,
    /// Outside [`MIN_DEVICE_RATE`]..=[`MAX_DEVICE_RATE`].
    UnsupportedRate(u32),
    /// The reduced ratio needs more polyphase branches than [`MAX_PHASES`].
    TooManyPhases {
        rate: u32,
        phases: u32,
    },
    /// A phase's coefficients do not sum to a usable DC gain.
    DegenerateFilter,
    Clock(ClockError),
}

impl fmt::Display for RateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroRate => f.write_str("sample rates must be nonzero"),
            Self::UnsupportedRate(rate) => write!(
                f,
                "device rate {rate} is outside {MIN_DEVICE_RATE}..={MAX_DEVICE_RATE}"
            ),
            Self::TooManyPhases { rate, phases } => write!(
                f,
                "device rate {rate} needs {phases} polyphase branches, more than {MAX_PHASES}"
            ),
            Self::DegenerateFilter => f.write_str("resampler phase has no usable DC gain"),
            Self::Clock(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RateError {}

impl From<ClockError> for RateError {
    fn from(error: ClockError) -> Self {
        Self::Clock(error)
    }
}

impl From<RateError> for std::io::Error {
    fn from(error: RateError) -> Self {
        std::io::Error::other(error.to_string())
    }
}

/// What one [`RateConverter::convert`] call did. Frames only; the converter
/// keeps no PCM of its own beyond its filter history.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ConvertReport {
    /// Timeline frames consumed. The caller retains anything it did not
    /// consume, exactly as it retains PCM the transport refused.
    pub input_frames: usize,
    /// Device frames written into the caller's output storage.
    pub output_frames: usize,
    /// Output samples the final clamp had to move. A resampled transient can
    /// overshoot the input peak; that is reported, never silently distorted.
    pub clipped: usize,
}

/// `sin(pi*n/d)/(pi*n/d)`, with the zeros taken from the integers.
///
/// Deriving the zero from `n % d` instead of from `sin` is what makes the
/// pass-through phase of an integer ratio exactly `[.., 1.0, ..]` rather than
/// `[.., 1.0, ..]` plus 1e-17 dust, and therefore what makes 48 -> 96 kHz
/// bit-exact on its even frames.
fn sinc_ratio(numerator: i64, denominator: i64) -> f64 {
    if numerator == 0 {
        return 1.0;
    }
    if numerator % denominator == 0 {
        return 0.0;
    }
    let x = core::f64::consts::PI * (numerator as f64) / (denominator as f64);
    x.sin() / x
}

/// Modified Bessel function of the first kind, order zero, by its power series.
/// Bounded iteration count and an explicit relative tolerance, so it is
/// deterministic rather than "until it converges".
fn bessel_i0(x: f64) -> f64 {
    let half = x / 2.0;
    let mut term = 1.0f64;
    let mut sum = 1.0f64;
    for step in 1..=64u32 {
        let factor = half / f64::from(step);
        term *= factor * factor;
        sum += term;
        if term <= sum * 1e-17 {
            break;
        }
    }
    sum
}

/// Kaiser window at `position` in -1..=1.
fn kaiser(position: f64, beta: f64) -> f64 {
    let radicand = 1.0 - position * position;
    if radicand <= 0.0 {
        return 0.0;
    }
    bessel_i0(beta * radicand.sqrt()) / bessel_i0(beta)
}

/// Timeline (48 kHz) stereo PCM to device-rate stereo PCM.
#[derive(Clone)]
pub struct RateConverter {
    ratio: RateRatio,
    /// `up * TAPS_PER_PHASE` coefficients, branch-major: `bank[p * TAPS + t]`
    /// is `h[p + t * up]`, the weight of `x[q - t]`. Empty when identity.
    bank: Box<[f32]>,
    /// The last [`TAPS_PER_PHASE`] input frames, indexed by input position and
    /// masked. Empty when identity.
    history: Box<[[f32; 2]]>,
    /// Per branch, the single unit tap index, or `usize::MAX` when the branch
    /// is a real convolution.
    pass_through: Box<[usize]>,
    /// Timeline frames consumed since the last [`RateConverter::reset`].
    input_frames: u64,
    /// Device frames produced since the last [`RateConverter::reset`].
    output_frames: u64,
    /// `(output_frames * down) mod up`, kept incrementally.
    phase: u64,
    /// `(output_frames * down) div up`: the input index the next output reads.
    source_index: u64,
}

impl RateConverter {
    /// Build the coefficient table for `timeline_rate -> device_rate`. This is
    /// the only allocation the converter ever performs.
    pub fn try_new(timeline_rate: u32, device_rate: u32) -> Result<Self, RateError> {
        if timeline_rate == 0 || device_rate == 0 {
            return Err(RateError::ZeroRate);
        }
        if !(MIN_DEVICE_RATE..=MAX_DEVICE_RATE).contains(&device_rate) {
            return Err(RateError::UnsupportedRate(device_rate));
        }
        let ratio = RateRatio::try_new(timeline_rate, device_rate)?;
        if ratio.up() > MAX_PHASES {
            return Err(RateError::TooManyPhases {
                rate: device_rate,
                phases: ratio.up(),
            });
        }
        let (bank, pass_through, history) = if ratio.is_identity() {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            let (bank, pass_through) = build_bank(ratio)?;
            (bank, pass_through, vec![[0.0f32; 2]; TAPS_PER_PHASE])
        };
        Ok(Self {
            ratio,
            bank: bank.into_boxed_slice(),
            history: history.into_boxed_slice(),
            pass_through: pass_through.into_boxed_slice(),
            input_frames: 0,
            output_frames: 0,
            phase: 0,
            source_index: 0,
        })
    }

    pub fn ratio(&self) -> RateRatio {
        self.ratio
    }
    /// 48 kHz -> 48 kHz: a copy, with no float in the path at all.
    pub fn is_identity(&self) -> bool {
        self.ratio.is_identity()
    }
    /// Constant delay this converter adds, in timeline frames. Zero for the
    /// identity path, [`TAPS_PER_PHASE`]/2 otherwise. Device frame `m` of a
    /// session carries timeline sample
    /// `origin + ratio.source_at(m) - group_delay_frames()`.
    pub fn group_delay_frames(&self) -> u64 {
        if self.is_identity() {
            0
        } else {
            (TAPS_PER_PHASE / 2) as u64
        }
    }
    pub fn input_frames(&self) -> u64 {
        self.input_frames
    }
    pub fn output_frames(&self) -> u64 {
        self.output_frames
    }

    /// Exact device-free conversion future, including a partially drained
    /// rational phase. Coefficients and history use their raw float bits.
    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        word(0x5253_4631);
        word(self.ratio.up());
        word(self.ratio.down());
        for value in [
            self.input_frames,
            self.output_frames,
            self.phase,
            self.source_index,
        ] {
            word(value as u32);
            word((value >> 32) as u32);
        }
        word(self.bank.len() as u32);
        for value in &self.bank {
            word(value.to_bits());
        }
        word(self.history.len() as u32);
        for frame in &self.history {
            word(frame[0].to_bits());
            word(frame[1].to_bits());
        }
        word(self.pass_through.len() as u32);
        for value in &self.pass_through {
            // The single-tap sentinel is canonical across host pointer widths.
            word(if *value == usize::MAX {
                u32::MAX
            } else {
                *value as u32
            });
        }
    }
    /// Bytes of fixed state. Constant from construction to drop: nothing in the
    /// conversion path grows, which is the structural form of "allocates
    /// nothing per block".
    pub fn state_bytes(&self) -> usize {
        core::mem::size_of_val(&*self.bank)
            + core::mem::size_of_val(&*self.history)
            + core::mem::size_of_val(&*self.pass_through)
    }

    /// Device frames that `input_frames` further timeline frames will produce,
    /// including any output already earned but not yet drained. Sizing an
    /// output buffer with this guarantees `convert` consumes the whole block.
    pub fn output_frames_for(&self, input_frames: usize) -> Result<u64, RateError> {
        let total = self
            .ratio
            .target_frames(self.input_frames.saturating_add(input_frames as u64))?;
        Ok(total.saturating_sub(self.output_frames))
    }

    /// Drop the filter history and the position counters, keeping the table.
    ///
    /// This is the re-prime after a device loss: the converter restarts at a
    /// logical position the caller chooses, with a zero-primed delay line, and
    /// it allocates nothing to do it.
    pub fn reset(&mut self) {
        self.history.fill([0.0; 2]);
        self.input_frames = 0;
        self.output_frames = 0;
        self.phase = 0;
        self.source_index = 0;
    }

    /// Convert as much of `input` as `output` has room for.
    ///
    /// No allocation, no file access, no logging, no blocking. Consumes input
    /// only while output remains, so a short `output` leaves the tail of
    /// `input` for the caller to resubmit — the same retention discipline the
    /// transport applies under backpressure.
    pub fn convert(&mut self, input: &[StereoFrame], output: &mut [StereoFrame]) -> ConvertReport {
        if self.is_identity() {
            let frames = input.len().min(output.len());
            output[..frames].copy_from_slice(&input[..frames]);
            self.input_frames += frames as u64;
            self.output_frames += frames as u64;
            self.source_index = self.input_frames;
            return ConvertReport {
                input_frames: frames,
                output_frames: frames,
                clipped: 0,
            };
        }
        let mut report = ConvertReport::default();
        self.drain(output, &mut report);
        for frame in input {
            // A frame is consumable while output remains, and also when it can
            // produce no output at all (decimation drops it into the history
            // and nothing else) — otherwise the last frame of an exactly sized
            // block would be left behind for ever.
            if report.output_frames == output.len() && self.source_index <= self.input_frames {
                break;
            }
            let slot = (self.input_frames as usize) & (TAPS_PER_PHASE - 1);
            self.history[slot] = [f32::from(frame[0]), f32::from(frame[1])];
            self.input_frames += 1;
            report.input_frames += 1;
            self.drain(output, &mut report);
        }
        report
    }

    /// Emit every output frame whose newest input is already in the history.
    fn drain(&mut self, output: &mut [StereoFrame], report: &mut ConvertReport) {
        while report.output_frames < output.len()
            && self.input_frames > 0
            && self.source_index < self.input_frames
        {
            debug_assert_eq!(self.source_index, self.input_frames - 1);
            let frame = self.filter();
            output[report.output_frames] = [
                clamp_to_i16(frame[0], &mut report.clipped),
                clamp_to_i16(frame[1], &mut report.clipped),
            ];
            report.output_frames += 1;
            self.advance();
        }
    }

    /// One output frame from the current branch and input position.
    fn filter(&self) -> [f32; 2] {
        let base = (self.input_frames as usize).wrapping_sub(1);
        let branch = self.phase as usize;
        let tap = self.pass_through[branch];
        if tap != usize::MAX {
            return self.history[base.wrapping_sub(tap) & (TAPS_PER_PHASE - 1)];
        }
        let coefficients = &self.bank[branch * TAPS_PER_PHASE..(branch + 1) * TAPS_PER_PHASE];
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for (tap, weight) in coefficients.iter().enumerate() {
            let sample = self.history[base.wrapping_sub(tap) & (TAPS_PER_PHASE - 1)];
            left += weight * sample[0];
            right += weight * sample[1];
        }
        [left, right]
    }

    /// `m -> m + 1`: `phase += down`, carrying whole `up`s into the input index.
    fn advance(&mut self) {
        self.output_frames += 1;
        let phase = self.phase + u64::from(self.ratio.down());
        let up = u64::from(self.ratio.up());
        self.source_index += phase / up;
        self.phase = phase % up;
    }
}

/// Round half away from zero into `i16`, counting the samples the clamp moved.
fn clamp_to_i16(value: f32, clipped: &mut usize) -> i16 {
    let rounded = if value >= 0.0 {
        (value + 0.5).floor()
    } else {
        (value - 0.5).ceil()
    };
    if rounded > f32::from(i16::MAX) {
        *clipped += 1;
        return i16::MAX;
    }
    if rounded < f32::from(i16::MIN) {
        *clipped += 1;
        return i16::MIN;
    }
    rounded as i16
}

/// The polyphase bank and its pass-through branches.
fn build_bank(ratio: RateRatio) -> Result<(Vec<f32>, Vec<usize>), RateError> {
    let up = ratio.up() as usize;
    let length = up * TAPS_PER_PHASE;
    let centre = (length / 2) as i64;
    // Cutoff at the lower of the two Nyquists, expressed as the sinc's integer
    // denominator: max(up, down) at the interpolated rate.
    let cutoff = i64::from(ratio.up().max(ratio.down()));
    let gain = ratio.up() as f64 / cutoff as f64;
    let half = length as f64 / 2.0;
    let mut prototype = vec![0.0f64; length];
    for (index, value) in prototype.iter_mut().enumerate() {
        if index == 0 {
            // Forced zero: its mirror at `length` is not stored, and dropping
            // it keeps the used kernel exactly symmetric about `centre`, which
            // is what makes the group delay exactly TAPS_PER_PHASE/2.
            continue;
        }
        let offset = index as i64 - centre;
        *value = gain * kaiser(offset as f64 / half, KAISER_BETA) * sinc_ratio(offset, cutoff);
    }
    let mut bank = vec![0.0f32; length];
    let mut pass_through = vec![usize::MAX; up];
    for branch in 0..up {
        let mut sum = 0.0f64;
        for tap in 0..TAPS_PER_PHASE {
            sum += prototype[branch + tap * up];
        }
        if !sum.is_finite() || sum.abs() < 1e-6 {
            return Err(RateError::DegenerateFilter);
        }
        for tap in 0..TAPS_PER_PHASE {
            bank[branch * TAPS_PER_PHASE + tap] = (prototype[branch + tap * up] / sum) as f32;
        }
        let coefficients = &bank[branch * TAPS_PER_PHASE..(branch + 1) * TAPS_PER_PHASE];
        let unit = coefficients.iter().position(|value| *value == 1.0);
        if let Some(index) = unit
            && coefficients
                .iter()
                .enumerate()
                .all(|(tap, value)| tap == index || *value == 0.0)
        {
            pass_through[branch] = index;
        }
    }
    Ok((bank, pass_through))
}

#[cfg(test)]
#[path = "../tests/unit/resample/tests.rs"]
mod tests;
