//! Source-qualified libsd presets and a checkpointable SPU2 wet-return core.
//!
//! The sound library programs the topology and expands its address halfwords
//! by four. Profiles parse the library's own tables, embedded byte-exact from
//! its IRX module, never replacement room presets. The sample arithmetic is a
//! scalar functional model: alternating 24 kHz channel processing, the
//! documented 39-tap resampling filter, Q15 products, and saturated work RAM.
//! See PCSX2's SPU2/Reverb{,Resample}.cpp and
//! https://problemkaputt.de/psx-spx.htm#spureverbeffect.
use std::{fmt, io, mem::size_of, sync::Arc};

pub const SAMPLE_RATE: u32 = 48_000;
const MODE_COUNT: usize = 10;
const MAX_WORK_HALFWORDS: usize = 49_184;
const WORK_COUNTS_OFFSET: usize = 0;
const PRESETS_OFFSET: usize = MODE_COUNT * 4;
const PRESET_BYTES: usize = 68;
const HISTORY: usize = 64;
const FILTER: [i16; 39] = [
    -1, 0, 2, 0, -10, 0, 35, 0, -103, 0, 266, 0, -616, 0, 1332, 0, -2960, 0, 10246, 16384, 10246,
    0, -2960, 0, 1332, 0, -616, 0, 266, 0, -103, 0, 35, 0, -10, 0, 2, 0, -1,
];
/// Taps of [`FILTER`] whose coefficient is not zero.
const NONZERO_TAPS: usize = 21;
/// `(tap, coefficient)` of the input filter's non-zero taps.
const INPUT_FILTER: [(usize, i64); NONZERO_TAPS] = nonzero_taps(false);
/// The upsampling filter doubles each coefficient and saturates it to 16 bits.
const UPSAMPLE_FILTER: [(usize, i64); NONZERO_TAPS] = nonzero_taps(true);
/// Work-RAM sites one lane's network touches: SAME and DIFF reflections
/// (previous, source, destination), the four comb taps, then each all-pass
/// stage's delayed read and destination.
const SITES: usize = 14;

const fn nonzero_taps(upsample: bool) -> [(usize, i64); NONZERO_TAPS] {
    let mut taps = [(0, 0); NONZERO_TAPS];
    let mut found = 0;
    let mut tap = 0;
    while tap < FILTER.len() {
        let mut coefficient = FILTER[tap] as i64;
        if upsample {
            coefficient *= 2;
            if coefficient > i16::MAX as i64 {
                coefficient = i16::MAX as i64;
            } else if coefficient < i16::MIN as i64 {
                coefficient = i16::MIN as i64;
            }
        }
        if coefficient != 0 {
            taps[found] = (tap, coefficient);
            found += 1;
        }
        tap += 1;
    }
    assert!(found == NONZERO_TAPS);
    taps
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Preset {
    update_mask: u32,
    parameters: [u16; 32],
    work_halfwords: usize,
}

/// Immutable source admissions shared by both physical effect cores.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QualifiedReverbProfile {
    presets: [Preset; MODE_COUNT],
}

impl QualifiedReverbProfile {
    /// The sound library's effect tables, embedded from IRX file bytes
    /// 0x4B48..0x4E18. Each preset has a leading u32 register mask followed
    /// by 32 raw hardware halfwords (stride 68).
    pub fn usa_libsd() -> io::Result<Self> {
        Self::read_tables(&crate::embedded::LIBSD_REVERB_TABLES)
    }

    fn read_tables(bytes: &[u8]) -> io::Result<Self> {
        let word = |at: usize| -> io::Result<u32> {
            let raw: [u8; 4] = bytes
                .get(
                    at..at
                        .checked_add(4)
                        .ok_or_else(|| invalid("libsd word overflow"))?,
                )
                .ok_or_else(|| invalid("truncated libsd reverb table word"))?
                .try_into()
                .map_err(|_| invalid("truncated libsd reverb table word"))?;
            Ok(u32::from_le_bytes(raw))
        };
        let mut presets = [Preset {
            update_mask: 0,
            parameters: [0; 32],
            work_halfwords: 0,
        }; MODE_COUNT];
        for (mode, preset) in presets.iter_mut().enumerate() {
            let halfwords = usize::try_from(word(WORK_COUNTS_OFFSET + mode * 4)?)
                .map_err(|_| invalid("libsd workspace count cannot be represented"))?
                .checked_mul(4)
                .filter(|count| *count > 0 && *count <= MAX_WORK_HALFWORDS)
                .ok_or_else(|| invalid("libsd workspace exceeds qualified SPU2 effect memory"))?;
            let at = PRESETS_OFFSET + mode * PRESET_BYTES;
            preset.update_mask = word(at)?;
            preset.work_halfwords = halfwords;
            let raw = bytes
                .get(at + 4..at + PRESET_BYTES)
                .ok_or_else(|| invalid("truncated libsd hardware preset"))?;
            for (parameter, raw) in preset.parameters.iter_mut().zip(raw.chunks_exact(2)) {
                *parameter = u16::from_le_bytes([raw[0], raw[1]]);
            }
        }
        Ok(Self { presets })
    }

    pub fn work_bytes(&self, mode: u8) -> io::Result<usize> {
        Ok(self.preset(mode)?.work_halfwords * size_of::<i16>())
    }

    pub fn hardware_parameters(&self, mode: u8) -> io::Result<&[u16; 32]> {
        Ok(&self.preset(mode)?.parameters)
    }

    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
    }

    fn preset(&self, mode: u8) -> io::Result<&Preset> {
        self.presets
            .get(usize::from(mode))
            .ok_or_else(|| invalid("libsd effect mode is outside0..9"))
    }
}

/// Calls at the actual driver hardware-write/clear completion boundaries.
/// Sound-driver dirty bytes, DMA acknowledgements, and EE task 9 belong to the source
/// service, so applying a write here never fabricates another frame delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectWrite {
    /// Sets the effect attributes. Bit 0x100 clears work RAM; bit 0x200 chooses
    /// the DMA channel and has no further arithmetic effect here.
    SetEffectAttr {
        mode: u32,
        depth: [i16; 2],
        delay: u32,
        feedback: u32,
    },
    /// Raw signed EVOLL/R; already transformed by the sound driver if appropriate.
    OutputLevel([i16; 2]),
    /// Disabling the effect inhibits RAM writes; reading its tail continues.
    Enable(bool),
    /// A completed work-area clear, end-aligned using this mode's size. The
    /// room clear uses mode 7, even when its requested room is HALL.
    ClearWorkArea { mode: u8 },
    /// A physical zero-DMA copy into the full end-aligned49184-halfword area.
    /// Offsets/counts are halfwords. Partial copies remain audible if an
    /// independently scheduled EVOL write enables output before DMA ends.
    ClearWorkRange { offset: u32, halfwords: u32 },
}

/// Signed products divide toward zero before the low 16 bits are written.
/// The raw d byte is not clamped to 127; phases 1/2/3 negate L/R/both.
pub fn effect_output_levels(depth: [i16; 2], d: u8, phase: u8) -> [i16; 2] {
    let mut levels = [
        i32::from(depth[0]) * (127 - i32::from(d)) / 64,
        i32::from(depth[1]) * i32::from(d) / 64,
    ];
    match phase {
        1 => levels[0] = -levels[0],
        2 => levels[1] = -levels[1],
        3 => {
            levels[0] = -levels[0];
            levels[1] = -levels[1];
        }
        _ => {}
    }
    levels.map(|level| level as i16)
}

/// One lane's network offsets for a core's current parameters and mode.
#[derive(Debug, Clone, Copy)]
enum Sites {
    /// Offsets already reduced into the `count` halfwords that end the work
    /// RAM at `base + count`.
    Reduced {
        count: usize,
        base: usize,
        offsets: [usize; SITES],
    },
    /// An empty area, or one larger than the work RAM, keeps the unreduced
    /// arithmetic and its failures.
    Unreduced([i64; SITES]),
}

/// Both lanes' network addressing, valid until the core's next
/// [`ReverbCore::apply`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Taps([Sites; 2]);

/// One physical SPU2 effect core. No per-sample allocation or source I/O.
/// RAM covers the largest end-aligned region so an uncleared mode
/// change retains the same overlapping words, including words outside the
/// smaller currently selected region. The qualified sound service
/// owns two instances shared by all of its admitted voices.
#[serde_with::serde_as]
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ReverbCore {
    /// Saved once per snapshot and shared again by every core that held it.
    #[serde_as(as = "lycoris_core::snapshot::Shared")]
    profile: Arc<QualifiedReverbProfile>,
    core: u8,
    mode: u8,
    delay: u32,
    feedback: u32,
    parameters: [u16; 32],
    levels: [i16; 2],
    write_enabled: bool,
    memory: Vec<i16>,
    samples: u64,
    history_position: u8,
    #[serde_as(as = "[[_; HISTORY]; 2]")]
    input_history: [[i16; HISTORY]; 2],
    #[serde_as(as = "[[_; HISTORY]; 2]")]
    output_history: [[i16; HISTORY]; 2],
}

impl fmt::Debug for ReverbCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReverbCore")
            .field("core", &self.core)
            .field("mode", &self.mode)
            .field("levels", &self.levels)
            .field("write_enabled", &self.write_enabled)
            .field("samples", &self.samples)
            .field("history_position", &self.history_position)
            .field("ram_halfwords", &self.memory.len())
            .finish_non_exhaustive()
    }
}

impl ReverbCore {
    /// Hardware cold state. The sound driver's initialization must supply its actual HALL,
    /// EVOL and enable writes; construction does not silently select a room.
    pub fn new(profile: Arc<QualifiedReverbProfile>, core: usize) -> io::Result<Self> {
        let core = u8::try_from(core)
            .ok()
            .filter(|core| *core < 2)
            .ok_or_else(|| invalid("SPU2 effect core is outside0..1"))?;
        let parameters = profile.preset(0)?.parameters;
        let mut memory = Vec::new();
        memory
            .try_reserve_exact(MAX_WORK_HALFWORDS)
            .map_err(io::Error::other)?;
        memory.resize(MAX_WORK_HALFWORDS, 0);
        Ok(Self {
            profile,
            core,
            mode: 0,
            delay: 0,
            feedback: 0,
            parameters,
            levels: [0; 2],
            write_enabled: false,
            memory,
            samples: 0,
            history_position: 0,
            input_history: [[0; HISTORY]; 2],
            output_history: [[0; HISTORY]; 2],
        })
    }

    pub fn apply(&mut self, write: EffectWrite) -> io::Result<()> {
        match write {
            EffectWrite::SetEffectAttr {
                mode,
                depth,
                delay,
                feedback,
            } => {
                let selected = (mode & 0xff) as u8;
                let preset = *self.profile.preset(selected)?;
                let clear = mode & 0x100 != 0;
                if clear && self.write_enabled {
                    self.clear_area(self.mode)?;
                }
                let mut parameters = preset.parameters;
                // The library keeps raw 32-bit attributes and publishes the
                // low 16 bits of these derived parameters.
                if matches!(selected, 7 | 8) {
                    let offset = delay.wrapping_add(1).wrapping_shl(5);
                    parameters[10] = offset
                        .wrapping_mul(2)
                        .wrapping_sub(u32::from(parameters[0]))
                        as u16;
                    parameters[11] = offset.wrapping_sub(u32::from(parameters[1])) as u16;
                    for (destination, base) in [(16, 17), (12, 13), (27, 29), (26, 28)] {
                        parameters[destination] =
                            u32::from(parameters[base]).wrapping_add(offset) as u16;
                    }
                    parameters[7] = feedback.wrapping_mul(258) as u16;
                }
                for (index, parameter) in parameters.into_iter().enumerate() {
                    if preset.update_mask == 0 || preset.update_mask & (1 << index) != 0 {
                        self.parameters[index] = parameter;
                    }
                }
                self.mode = selected;
                self.delay = if matches!(selected, 7 | 8) { delay } else { 0 };
                self.feedback = if matches!(selected, 7 | 8) {
                    feedback
                } else {
                    0
                };
                self.levels = depth;
                if clear {
                    self.clear_area(selected)?;
                }
            }
            EffectWrite::OutputLevel(levels) => self.levels = levels,
            EffectWrite::Enable(enabled) => self.write_enabled = enabled,
            EffectWrite::ClearWorkArea { mode } => self.clear_area(mode)?,
            EffectWrite::ClearWorkRange { offset, halfwords } => {
                let start = usize::try_from(offset)
                    .map_err(|_| invalid("SPU2 clear offset cannot be represented"))?;
                let end = start
                    .checked_add(
                        usize::try_from(halfwords)
                            .map_err(|_| invalid("SPU2 clear count cannot be represented"))?,
                    )
                    .filter(|end| *end <= self.memory.len())
                    .ok_or_else(|| invalid("SPU2 zero DMA exceeds its source work area"))?;
                self.memory[start..end].fill(0);
            }
        }
        Ok(())
    }

    fn clear_area(&mut self, mode: u8) -> io::Result<()> {
        let count = self.profile.preset(mode)?.work_halfwords;
        // Clear mode 0 returns before DMA and does not reset FIR/phase.
        if mode != 0 {
            let start = self.memory.len() - count;
            self.memory[start..].fill(0);
        }
        Ok(())
    }

    /// Consume the sum of post-envelope/voice-volume wet contributions.
    /// The returned wet stereo already includes signed EVOL Q15 scaling;
    /// the caller combines it with dry output and applies final saturation.
    pub fn process(&mut self, input: [i32; 2]) -> [i32; 2] {
        self.process_sites(input, |core, lane| core.sites(lane))
    }

    /// [`Self::process`] with addressing from [`Self::taps`], taken after
    /// the last [`Self::apply`].
    pub(crate) fn process_with(&mut self, taps: &Taps, input: [i32; 2]) -> [i32; 2] {
        self.process_sites(input, |_, lane| taps.0[lane])
    }

    /// Network addressing for both lanes until the next [`Self::apply`].
    pub(crate) fn taps(&self) -> Taps {
        Taps([self.sites(0), self.sites(1)])
    }

    #[inline]
    fn process_sites(
        &mut self,
        input: [i32; 2],
        sites: impl FnOnce(&Self, usize) -> Sites,
    ) -> [i32; 2] {
        let position = usize::from(self.history_position);
        for (lane, sample) in input.into_iter().enumerate() {
            self.input_history[lane][position] = saturate(sample as i64);
        }
        let lane = (self.samples & 1) as usize;
        let filtered = convolution(&self.input_history[lane], position, false);
        let sites = sites(self, lane);
        let half_sample = self.network(lane, filtered, &sites);
        self.output_history[lane][position] = half_sample;
        self.output_history[lane ^ 1][position] = 0;
        self.samples = self.samples.wrapping_add(1);
        self.history_position = ((position + 1) & (HISTORY - 1)) as u8;
        std::array::from_fn(|lane| {
            let filtered = convolution(
                &self.output_history[lane],
                usize::from(self.history_position),
                true,
            );
            q15(i64::from(filtered), self.levels[lane]) as i32
        })
    }

    fn network(&mut self, lane: usize, filtered: i16, sites: &Sites) -> i16 {
        let at = self.addresses(sites);
        let gain = |index: usize| self.parameters[index] as i16;
        let read = |site: usize| i64::from(self.memory[at[site]]);
        let input = q15(i64::from(filtered), gain(30 + lane));
        let mut writes = [(0, 0); 4];
        // SAME uses its own channel source; DIFF uses the opposite source.
        for (reflection, write) in writes.iter_mut().take(2).enumerate() {
            let site = reflection * 3;
            let previous = read(site);
            let reflected = q15(read(site + 1), gain(7));
            let blended = previous + q15(input + reflected - previous, gain(2));
            *write = (at[site + 2], saturate(blended));
        }
        let mut signal: i64 = (0..4).map(|tap| q15(read(6 + tap), gain(3 + tap))).sum();
        for (stage, write) in writes.iter_mut().skip(2).enumerate() {
            let site = 10 + stage * 2;
            let delayed = read(site);
            let stored = signal - q15(delayed, gain(8 + stage));
            signal = delayed + q15(stored, gain(8 + stage));
            *write = (at[site + 1], saturate(stored));
        }
        if self.write_enabled {
            for (index, value) in writes {
                self.memory[index] = value;
            }
        }
        saturate(signal)
    }

    /// The network's work-RAM offsets for `lane`, in [`SITES`] order.
    fn offsets(&self, lane: usize) -> [i64; SITES] {
        let at = |index: usize| i64::from(self.parameters[index]) * 4;
        let back = |index: usize, delay: usize| {
            (i64::from(self.parameters[index]) - i64::from(self.parameters[delay])) * 4
        };
        [
            at(10 + lane) - 1,
            at(16 + lane),
            at(10 + lane),
            at(18 + lane) - 1,
            at(24 + (lane ^ 1)),
            at(18 + lane),
            at(12 + lane),
            at(14 + lane),
            at(20 + lane),
            at(22 + lane),
            back(26 + lane, 0),
            at(26 + lane),
            back(28 + lane, 1),
            at(28 + lane),
        ]
    }

    fn sites(&self, lane: usize) -> Sites {
        let offsets = self.offsets(lane);
        let count = self.profile.presets[usize::from(self.mode)].work_halfwords;
        if count == 0 || count > self.memory.len() {
            return Sites::Unreduced(offsets);
        }
        Sites::Reduced {
            count,
            base: self.memory.len() - count,
            // An offset and its remainder land on the same word once the
            // sample position is added.
            offsets: offsets.map(|offset| offset.rem_euclid(count as i64) as usize),
        }
    }

    /// Every network address for the current sample, in [`SITES`] order.
    #[inline]
    fn addresses(&self, sites: &Sites) -> [usize; SITES] {
        match *sites {
            Sites::Reduced {
                count,
                base,
                offsets,
            } => {
                let relative = ((self.samples >> 1) % count as u64) as usize;
                offsets.map(|offset| {
                    let mut at = relative + offset;
                    if at >= count {
                        at -= count;
                    }
                    base + at
                })
            }
            Sites::Unreduced(offsets) => offsets.map(|offset| self.index(offset)),
        }
    }

    fn index(&self, offset: i64) -> usize {
        let count = self.profile.presets[usize::from(self.mode)].work_halfwords;
        let relative = ((self.samples >> 1) % count as u64) as i64;
        self.memory.len() - count + (relative + offset).rem_euclid(count as i64) as usize
    }

    #[cfg(test)]
    fn read(&self, offset: i64) -> i64 {
        i64::from(self.memory[self.index(offset)])
    }

    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>() + self.memory.capacity() * size_of::<i16>()
    }

    /// Bounds a loaded snapshot must keep before any sample indexes them.
    pub(crate) fn validate_restored(&self) -> io::Result<()> {
        if self.core > 1
            || usize::from(self.mode) >= MODE_COUNT
            || usize::from(self.history_position) >= HISTORY
            || self.memory.len() != MAX_WORK_HALFWORDS
        {
            return Err(invalid(
                "restored SPU2 effect core is outside its qualified extent",
            ));
        }
        Ok(())
    }

    pub fn fold_future(&self, fold: &mut dyn FnMut(u32)) {
        // Version distinguishes scalar full convolution from host SIMD laws.
        fold(0x5256_5231);
        fold(u32::from(self.core));
        fold(u32::from(self.mode));
        fold(self.delay);
        fold(self.feedback);
        fold(u32::from(self.write_enabled));
        fold(self.samples as u32);
        fold((self.samples >> 32) as u32);
        fold(u32::from(self.history_position));
        for value in self.parameters {
            fold(u32::from(value));
        }
        for value in self.levels {
            fold(u32::from(value as u16));
        }
        fold(self.memory.len() as u32);
        for &sample in &self.memory {
            fold(u32::from(sample as u16));
        }
        for history in self.input_history.iter().chain(&self.output_history) {
            for &sample in history {
                fold(u32::from(sample as u16));
            }
        }
    }
}

fn q15(sample: i64, gain: i16) -> i64 {
    (sample * i64::from(gain)) >> 15
}

fn saturate(value: i64) -> i16 {
    value.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

/// Zero taps add nothing to the exact integer sum, so only the others are
/// read.
#[inline]
fn convolution(history: &[i16; HISTORY], next: usize, upsample: bool) -> i16 {
    let start = next.wrapping_sub(FILTER.len()) & (HISTORY - 1);
    let filter = if upsample {
        &UPSAMPLE_FILTER
    } else {
        &INPUT_FILTER
    };
    let mut sum = 0i64;
    for &(tap, coefficient) in filter {
        sum += i64::from(history[(start + tap) & (HISTORY - 1)]) * coefficient;
    }
    saturate(sum >> 15)
}

#[cfg(test)]
#[path = "../tests/unit/reverb/tests.rs"]
pub(crate) mod tests;
