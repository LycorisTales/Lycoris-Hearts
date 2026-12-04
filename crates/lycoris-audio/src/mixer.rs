//! The 48-voice SPU2 mix, driven by [`crate::sequencer::VoiceEvent`]s.
//!
//! The mixer owns the hardware side: one [`crate::voice::Voice`] per voice
//! slot, a fixed-size i32 accumulator and the saturation into stereo `i16`.
//! Which slot a note takes and when a voice is stolen is the sound driver's
//! decision, owned by the interpreter. `Mixer::new` takes every buffer it will
//! ever need; `render` allocates, reads and blocks on nothing. Voices add into
//! a signed 32-bit accumulator clamped once into `i16`, as the SPU2 sums its
//! 24 voices per core. `render_buses` exposes the two physical wet inputs;
//! this mixer owns no effect tail, master volume or core-to-core routing.
//! [`RenderStats::clipped`] counts every clamped sample.
use crate::bank::SeBankSet;
use crate::sequencer::{Synth, VoiceEvent};
use crate::voice::Voice;
use std::{io, mem::size_of};

/// Frames a block holds by default: one 60 Hz engine frame at 48 kHz, so a
/// block is exactly the work of one sound-driver frame.
pub const DEFAULT_BLOCK_FRAMES: usize = 800;

/// Bus renders hold at most 48 voices, so `frame * RETIRE_STRIDE + slot`
/// orders their retirements by frame and then by slot.
const RETIRE_STRIDE: usize = 64;

/// What one `render` call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderStats {
    pub frames: usize,
    /// Voices that produced at least one sample.
    pub sounding: usize,
    /// Samples the final clamp had to move.
    pub clipped: usize,
    /// Largest absolute sample in the block, after the clamp.
    pub peak: i32,
    /// Sum of squares of both channels, for an RMS the caller can report
    /// without keeping the PCM.
    pub energy: u64,
}

/// Borrowed interleaved stereo sums before any core/output clamp or EVOL.
/// The caller applies actual hardware wet masks and processes each physical
/// effect core once per 48 kHz sample. No voice is advanced a second time.
pub struct MixBuses<'a> {
    pub frames: usize,
    pub sounding: usize,
    pub dry: &'a [i32],
    pub wet: [&'a [i32]; 2],
    /// The share of `dry` that the speech voices ([`Mixer::set_speech_mask`])
    /// contributed. It is already inside `dry`; nothing is summed twice.
    pub speech: &'a [i32],
    /// The share of `dry` that world-sound voices ([`Mixer::set_haptic_mask`])
    /// contributed, for HD haptics. Also already inside `dry`.
    pub haptic: &'a [i32],
}

/// The SPU2 voice bank.
#[derive(Debug)]
pub struct Mixer {
    voices: Vec<Option<Voice>>,
    accumulator: Vec<i32>,
    wet_accumulator: [Vec<i32>; 2],
    speech_accumulator: Vec<i32>,
    /// `accumulator` before a speech voice added to it.
    speech_scratch: Vec<i32>,
    /// Voice slots holding speech, one bit per slot.
    speech_mask: u64,
    haptic_accumulator: Vec<i32>,
    /// Voice slots holding world sounds, one bit per slot.
    haptic_mask: u64,
    retired: Vec<usize>,
    block_frames: usize,
}

impl Mixer {
    /// `block_frames` must be nonzero; it fixes every buffer this mixer owns.
    pub fn new(voice_count: usize, block_frames: usize) -> Self {
        let block_frames = block_frames.max(1);
        let mut retired = Vec::new();
        retired.reserve_exact(voice_count);
        Self {
            voices: vec![None; voice_count],
            accumulator: vec![0; block_frames * 2],
            wet_accumulator: std::array::from_fn(|_| vec![0; block_frames * 2]),
            speech_accumulator: vec![0; block_frames * 2],
            speech_scratch: vec![0; block_frames * 2],
            speech_mask: 0,
            haptic_accumulator: vec![0; block_frames * 2],
            haptic_mask: 0,
            retired,
            block_frames,
        }
    }
    pub fn block_frames(&self) -> usize {
        self.block_frames
    }
    pub fn voices(&self) -> &[Option<Voice>] {
        &self.voices
    }
    pub fn sounding(&self) -> usize {
        self.voices.iter().filter(|slot| slot.is_some()).count()
    }

    /// Which voice slots carry speech, so `render_buses` can report their
    /// dry share. Listener-only: it changes no voice and no summed sample.
    pub(crate) fn set_speech_mask(&mut self, mask: u64) {
        self.speech_mask = mask;
    }

    /// Which voice slots carry world sounds, for the haptic share. Listener-only.
    pub(crate) fn set_haptic_mask(&mut self, mask: u64) {
        self.haptic_mask = mask;
    }

    pub(crate) fn references_bank(&self, bank: usize) -> bool {
        self.voices
            .iter()
            .flatten()
            .any(|voice| voice.key().body_bank == bank)
    }

    /// Inline mixer plus owned voice and reused sample/index scratch.
    pub(crate) fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(
                self.voices
                    .capacity()
                    .saturating_mul(size_of::<Option<Voice>>()),
            )
            .saturating_add(self.accumulator.capacity().saturating_mul(size_of::<i32>()))
            .saturating_add(
                self.wet_accumulator
                    .iter()
                    .chain([
                        &self.speech_accumulator,
                        &self.speech_scratch,
                        &self.haptic_accumulator,
                    ])
                    .map(|bus| bus.capacity().saturating_mul(size_of::<i32>()))
                    .fold(0usize, usize::saturating_add),
            )
            .saturating_add(self.retired.capacity().saturating_mul(size_of::<usize>()))
    }

    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        crate::voice::fold_usize(word, self.block_frames);
        crate::voice::fold_usize(word, self.voices.len());
        for voice in &self.voices {
            word(u32::from(voice.is_some()));
            if let Some(voice) = voice {
                voice.fold_future(word);
            }
        }
        // Render overwrites accumulator/retired scratch before using either.
    }

    /// Apply one frame's events, in the order the interpreter emitted them.
    pub fn apply(&mut self, events: &[VoiceEvent]) {
        for event in events {
            match *event {
                VoiceEvent::KeyOn { voice, key, .. } => {
                    if let Some(slot) = self.voices.get_mut(voice) {
                        *slot = Some(Voice::key_on(key));
                    }
                }
                VoiceEvent::KeyOff { voice } => {
                    if let Some(Some(slot)) = self.voices.get_mut(voice) {
                        slot.key_off();
                    }
                }
                VoiceEvent::Stolen { voice } => {
                    if let Some(slot) = self.voices.get_mut(voice) {
                        *slot = None;
                    }
                }
                VoiceEvent::Retune { voice, pitch } => {
                    if let Some(Some(slot)) = self.voices.get_mut(voice) {
                        slot.set_pitch(pitch);
                    }
                }
                VoiceEvent::Relevel { voice, voll, volr } => {
                    if let Some(Some(slot)) = self.voices.get_mut(voice) {
                        slot.set_volume(voll, volr);
                    }
                }
                VoiceEvent::Dropped { .. } | VoiceEvent::SequenceEnd { .. } => {}
            }
        }
    }

    /// Render one block of interleaved stereo into caller-owned storage.
    ///
    /// `out` must be `2 * frames` long and `frames` at most
    /// [`Mixer::block_frames`]. Voices whose envelope reached silence are
    /// released and their indices handed back to `synth`, which is where the
    /// free-voice ring lives.
    pub fn render(&mut self, banks: &SeBankSet, synth: &mut Synth, out: &mut [i16]) -> RenderStats {
        let frames = (out.len() / 2).min(self.block_frames);
        let samples = frames * 2;
        let sounding = self.accumulate(banks, synth, frames, false);
        let accumulator = &self.accumulator[..samples];
        let mut stats = RenderStats {
            frames,
            sounding,
            ..RenderStats::default()
        };
        for (target, value) in out[..samples].iter_mut().zip(accumulator.iter()) {
            let clamped = (*value).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            if clamped != *value {
                stats.clipped += 1;
            }
            stats.peak = stats.peak.max(clamped.abs());
            stats.energy += (clamped as i64 * clamped as i64) as u64;
            *target = clamped as i16;
        }
        for target in out.iter_mut().skip(samples) {
            *target = 0;
        }
        stats
    }

    /// Produce dry and SPU2 core0/core1 wet buses from the same samples.
    /// Extent errors are explicit and occur before any physical voice moves.
    /// Finished voices go back to `synth` in the order one-frame renders
    /// would hand them back: by the frame they finished on, then by slot.
    pub fn render_buses<'a>(
        &'a mut self,
        banks: &SeBankSet,
        synth: &mut Synth,
        frames: usize,
    ) -> io::Result<MixBuses<'a>> {
        if frames > self.block_frames || self.voices.len() > 48 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native mixer bus extent exceeds its block or48 physical voices",
            ));
        }
        let sounding = self.accumulate(banks, synth, frames, true);
        let samples = frames * 2;
        Ok(MixBuses {
            frames,
            sounding,
            dry: &self.accumulator[..samples],
            wet: [
                &self.wet_accumulator[0][..samples],
                &self.wet_accumulator[1][..samples],
            ],
            speech: &self.speech_accumulator[..samples],
            haptic: &self.haptic_accumulator[..samples],
        })
    }

    fn accumulate(
        &mut self,
        banks: &SeBankSet,
        synth: &mut Synth,
        frames: usize,
        wet: bool,
    ) -> usize {
        let samples = frames * 2;
        let accumulator = &mut self.accumulator[..samples];
        accumulator.fill(0);
        if wet {
            for bus in &mut self.wet_accumulator {
                bus[..samples].fill(0);
            }
            self.speech_accumulator[..samples].fill(0);
            self.haptic_accumulator[..samples].fill(0);
        }
        self.retired.clear();
        // A bus render keys each retirement by its frame; a plain render
        // retires in slot order.
        let retire_key = |frame: usize, index: usize| {
            if wet {
                frame * RETIRE_STRIDE + index
            } else {
                index
            }
        };
        let mut sounding = 0;
        for (index, slot) in self.voices.iter_mut().enumerate() {
            let Some(voice) = slot.as_mut() else { continue };
            let key = *voice.key();
            let body = banks
                .bank(key.body_bank)
                .and_then(|bank| bank.bytes().get(key.body_start..));
            let Some(body) = body else {
                *slot = None;
                self.retired.push(retire_key(0, index));
                continue;
            };
            let speech = wet && index < 64 && self.speech_mask & (1 << index) != 0;
            let haptic = wet && index < 64 && self.haptic_mask & (1 << index) != 0;
            if speech || haptic {
                self.speech_scratch[..samples].copy_from_slice(accumulator);
            }
            let wet_bus = wet.then(|| &mut self.wet_accumulator[index / 24][..samples]);
            let rendered = voice.render_into_buses(body, accumulator, wet_bus);
            if rendered > 0 {
                sounding += 1;
            }
            if speech || haptic {
                let share = if speech {
                    &mut self.speech_accumulator
                } else {
                    &mut self.haptic_accumulator
                };
                for ((share, after), before) in share[..samples]
                    .iter_mut()
                    .zip(accumulator.iter())
                    .zip(&self.speech_scratch[..samples])
                {
                    *share += after - before;
                }
            }
            if voice.finished() {
                *slot = None;
                // The last rendered frame is the one it finished on; a voice
                // already silent at the block start finishes on frame 0.
                self.retired
                    .push(retire_key(rendered.saturating_sub(1), index));
            }
        }
        if wet {
            self.retired.sort_unstable();
        }
        for key in &self.retired {
            synth.retire_voice(if wet { key % RETIRE_STRIDE } else { *key });
        }
        sounding
    }
}

/// A snapshot saves the voices and the speech and haptic masks. The accumulators and the
/// retired-index list are scratch that every render overwrites before reading,
/// so a load rebuilds them at the saved block size, as [`Mixer::new`] does.
impl serde::Serialize for Mixer {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("Mixer", 4)?;
        state.serialize_field("voices", &self.voices)?;
        state.serialize_field("speech_mask", &self.speech_mask)?;
        state.serialize_field("haptic_mask", &self.haptic_mask)?;
        state.serialize_field("block_frames", &self.block_frames)?;
        state.end()
    }
}

impl<'de> serde::Deserialize<'de> for Mixer {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Saved {
            voices: Vec<Option<Voice>>,
            speech_mask: u64,
            #[serde(default)]
            haptic_mask: u64,
            block_frames: usize,
        }
        let saved = Saved::deserialize(deserializer)?;
        // The game's mixer holds 48 voices and 800-frame blocks; refuse an
        // extent that would allocate past any mixer this crate builds.
        if saved.block_frames == 0 || saved.block_frames > 1 << 16 || saved.voices.len() > 1024 {
            return Err(serde::de::Error::custom(
                "saved mixer extent is outside its bound",
            ));
        }
        let mut mixer = Self::new(saved.voices.len(), saved.block_frames);
        mixer.voices = saved.voices;
        mixer.speech_mask = saved.speech_mask;
        mixer.haptic_mask = saved.haptic_mask;
        Ok(mixer)
    }
}

/// A mixer clones by value so a timeline checkpoint can reproduce a block
/// sequence exactly. The accumulator and the retired-index scratch are
/// preallocated to the same capacities, so a restored mixer allocates nothing
/// in `render` either.
impl Clone for Mixer {
    fn clone(&self) -> Self {
        let mut retired = Vec::new();
        retired.reserve_exact(self.voices.len());
        Self {
            voices: self.voices.clone(),
            accumulator: self.accumulator.clone(),
            wet_accumulator: self.wet_accumulator.clone(),
            speech_accumulator: self.speech_accumulator.clone(),
            speech_scratch: self.speech_scratch.clone(),
            speech_mask: self.speech_mask,
            haptic_accumulator: self.haptic_accumulator.clone(),
            haptic_mask: self.haptic_mask,
            retired,
            block_frames: self.block_frames,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/mixer/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/mixer/buses.rs"]
mod buses_tests;
