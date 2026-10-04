//! Source-qualified libsd presets and a checkpointable SPU2 wet-return core.
//!
//! USA libsd 0x0C2C programs the topology; 0x0110 expands its address
//! halfwords by four. Profiles are read from the caller's actual IRX, never
//! supplied as replacement room presets. The sample arithmetic is an
//! independently written scalar functional model: alternating 24 kHz channel
//! processing, the documented 39-tap resampling filter, Q15 products, and
//! saturated work RAM. It follows the primary SPU2 functional reference, not
//! its host SIMD rounding shortcuts. Physical-console waveform equality has
//! not been established. See PCSX2's SPU2/Reverb{,Resample}.cpp and the original
//! hardware research at https://problemkaputt.de/psx-spx.htm#spureverbeffect.
use lycoris_core::sha256::Sha256;
use std::{fmt, io, mem::size_of, sync::Arc};

pub const USA_LIBSD_BYTES: usize = 28_661;
pub const USA_LIBSD_SHA256: &str =
    "d26a8dcd121ff4ded9c819b72864ea7f4e723932cc2eab1b4f0f1c93faad43ef";
pub const SAMPLE_RATE: u32 = 48_000;
const MODE_COUNT: usize = 10;
const MAX_WORK_HALFWORDS: usize = 49_184;
const WORK_COUNTS_FILE_OFFSET: usize = 0x4B48;
const PRESETS_FILE_OFFSET: usize = 0x4B70;
const PRESET_BYTES: usize = 68;
const HISTORY: usize = 64;
const FILTER: [i16; 39] = [
    -1, 0, 2, 0, -10, 0, 35, 0, -103, 0, 266, 0, -616, 0, 1332, 0, -2960, 0, 10246, 16384, 10246,
    0, -2960, 0, 1332, 0, -616, 0, 266, 0, -103, 0, 35, 0, -10, 0, 2, 0, -1,
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy)]
struct Preset {
    update_mask: u32,
    parameters: [u16; 32],
    work_halfwords: usize,
}

/// Immutable source admissions shared by both physical effect cores.
#[derive(Debug, Clone)]
pub struct QualifiedReverbProfile {
    identity: [u8; 32],
    presets: [Preset; MODE_COUNT],
}

impl QualifiedReverbProfile {
    /// Full USA Sound_Device_Library identity qualifies these bounded offsets.
    /// In its ELF, .data begins at address0x4A60/file0x4B10; the size table is
    /// address0x4A98, presets address0x4AC0. Each preset has a leading u32
    /// register mask followed by32 raw hardware halfwords (stride68).
    pub fn from_usa_libsd(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() != USA_LIBSD_BYTES {
            return Err(invalid("USA libsd IRX length is not qualified"));
        }
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let identity = hasher.finish();
        if Sha256::digest_hex(bytes) != USA_LIBSD_SHA256 {
            return Err(invalid("USA libsd IRX identity is not qualified"));
        }
        Self::read_tables(bytes, identity)
    }

    fn read_tables(bytes: &[u8], identity: [u8; 32]) -> io::Result<Self> {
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
            let halfwords = usize::try_from(word(WORK_COUNTS_FILE_OFFSET + mode * 4)?)
                .map_err(|_| invalid("libsd workspace count cannot be represented"))?
                .checked_mul(4)
                .filter(|count| *count > 0 && *count <= MAX_WORK_HALFWORDS)
                .ok_or_else(|| invalid("libsd workspace exceeds qualified SPU2 effect memory"))?;
            let at = PRESETS_FILE_OFFSET + mode * PRESET_BYTES;
            preset.update_mask = word(at)?;
            preset.work_halfwords = halfwords;
            let raw = bytes
                .get(at + 4..at + PRESET_BYTES)
                .ok_or_else(|| invalid("truncated libsd hardware preset"))?;
            for (parameter, raw) in preset.parameters.iter_mut().zip(raw.chunks_exact(2)) {
                *parameter = u16::from_le_bytes([raw[0], raw[1]]);
            }
        }
        Ok(Self { identity, presets })
    }

    pub fn source_identity(&self) -> [u8; 32] {
        self.identity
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
/// Csm dirty bytes, DMA acknowledgements, and EE task9 belong to the source
/// service, so applying a write here never fabricates another frame delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectWrite {
    /// libsd SetEffectAttr0x0C2C. Bit0x100 clears work RAM; bit0x200 chooses
    /// the native DMA channel and has no further arithmetic effect here.
    SetEffectAttr {
        mode: u32,
        depth: [i16; 2],
        delay: u32,
        feedback: u32,
    },
    /// Raw signed EVOLL/R; already transformed by Csm0x3D94 if appropriate.
    OutputLevel([i16; 2]),
    /// Disabling the effect inhibits RAM writes; reading its tail continues.
    Enable(bool),
    /// Completed libsd work-area clear, end-aligned using this mode's size.
    /// Csm room0x3B80 clears mode7, even when its requested room is HALL.
    ClearWorkArea { mode: u8 },
    /// A physical zero-DMA copy into the full end-aligned49184-halfword area.
    /// Offsets/counts are halfwords. Partial copies remain audible if an
    /// independently scheduled EVOL write enables output before DMA ends.
    ClearWorkRange { offset: u32, halfwords: u32 },
}

/// Csm0x3D94 divides signed products toward zero before writing low16 bits.
/// The raw d byte is not clamped to127; phases1/2/3 negateL/R/both.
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

/// One physical SPU2 effect core. No per-sample allocation or source I/O.
/// RAM covers the largest native end-aligned region so an uncleared mode
/// change retains the same overlapping words, including words outside the
/// smaller currently selected region. The qualified native sound service
/// owns two instances shared by all of its admitted voices.
#[derive(Clone)]
pub struct ReverbCore {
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
    input_history: [[i16; HISTORY]; 2],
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
    /// Hardware cold state. Csm initialization must supply its actual HALL,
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
                // USA libsd0x0E40..0x0F5C keeps raw32-bit attributes and
                // publishes the low16 bits of these derived parameters.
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
        // Native clear mode0 returns before DMA and does not reset FIR/phase.
        if mode != 0 {
            let start = self.memory.len() - count;
            self.memory[start..].fill(0);
        }
        Ok(())
    }

    /// Consume the sum of native post-envelope/voice-volume wet contributions.
    /// The returned wet stereo already includes signed EVOL Q15 scaling;
    /// the caller combines it with dry output and applies final saturation.
    pub fn process(&mut self, input: [i32; 2]) -> [i32; 2] {
        let position = usize::from(self.history_position);
        for (lane, sample) in input.into_iter().enumerate() {
            self.input_history[lane][position] = saturate(sample as i64);
        }
        let lane = (self.samples & 1) as usize;
        let filtered = convolution(&self.input_history[lane], position, false);
        let half_sample = self.network(lane, filtered);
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

    fn network(&mut self, lane: usize, filtered: i16) -> i16 {
        let gain = |index: usize| self.parameters[index] as i16;
        let input = q15(i64::from(filtered), gain(30 + lane));
        let mut writes = [(0, 0); 4];
        // SAME uses its own channel source; DIFF uses the opposite source.
        for (reflection, (destination, source)) in
            [(10 + lane, 16 + lane), (18 + lane, 24 + (lane ^ 1))]
                .into_iter()
                .enumerate()
        {
            let previous = self.read(i64::from(self.parameters[destination]) * 4 - 1);
            let reflected = q15(self.read(i64::from(self.parameters[source]) * 4), gain(7));
            let blended = previous + q15(input + reflected - previous, gain(2));
            writes[reflection] = (
                self.index(i64::from(self.parameters[destination]) * 4),
                saturate(blended),
            );
        }
        let mut signal: i64 = [12, 14, 20, 22]
            .into_iter()
            .enumerate()
            .map(|(tap, base)| {
                q15(
                    self.read(i64::from(self.parameters[base + lane]) * 4),
                    gain(3 + tap),
                )
            })
            .sum();
        for stage in 0..2 {
            let destination = self.parameters[26 + stage * 2 + lane];
            let delayed =
                self.read((i64::from(destination) - i64::from(self.parameters[stage])) * 4);
            let stored = signal - q15(delayed, gain(8 + stage));
            signal = delayed + q15(stored, gain(8 + stage));
            writes[2 + stage] = (self.index(i64::from(destination) * 4), saturate(stored));
        }
        if self.write_enabled {
            for (index, value) in writes {
                self.memory[index] = value;
            }
        }
        saturate(signal)
    }

    fn index(&self, offset: i64) -> usize {
        let count = self.profile.presets[usize::from(self.mode)].work_halfwords;
        let relative = ((self.samples >> 1) % count as u64) as i64;
        self.memory.len() - count + (relative + offset).rem_euclid(count as i64) as usize
    }

    fn read(&self, offset: i64) -> i64 {
        i64::from(self.memory[self.index(offset)])
    }

    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>() + self.memory.capacity() * size_of::<i16>()
    }

    pub fn fold_future(&self, fold: &mut dyn FnMut(u32)) {
        // Version distinguishes scalar full convolution from host SIMD laws.
        fold(0x5256_5231);
        for raw in self.profile.identity.chunks_exact(4) {
            fold(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]));
        }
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

fn convolution(history: &[i16; HISTORY], next: usize, upsample: bool) -> i16 {
    let start = next.wrapping_sub(FILTER.len()) & (HISTORY - 1);
    let sum: i64 = FILTER
        .iter()
        .enumerate()
        .map(|(tap, coefficient)| {
            let coefficient = if upsample {
                (i32::from(*coefficient) * 2).clamp(i32::from(i16::MIN), i32::from(i16::MAX))
            } else {
                i32::from(*coefficient)
            };
            i64::from(history[(start + tap) & (HISTORY - 1)]) * i64::from(coefficient)
        })
        .sum();
    saturate(sum >> 15)
}

#[cfg(test)]
#[path = "../tests/unit/reverb/tests.rs"]
pub(crate) mod tests;
