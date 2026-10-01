use crate::bank::{SeBank, SeBankSet};
use crate::clock::{ClockError, tick_to_sample};
use crate::mixer::{Mixer, RenderStats};
use crate::sequencer::{PlaySe, SeParams, Synth, VOICE_COUNT};
use std::io;

pub const VOICE_KIND: u32 = 3;

pub const VOICE_BANK_SLOT: i32 = -1;

pub const VOICE_P6: u8 = 0x70;

pub const VOICE_P7: u8 = 0x40;

pub const VOICE_P8: i16 = 0;
/// A kind-3 container holds one sequence record, id 0.
pub const VOICE_SEQUENCE_ID: u32 = 0;

pub const VOICE_BASE_MULTIPLIER: u32 = 1000;

/// The kind-3 alias a page voice resolves to: `base * 1000 + page`.
///
/// Event 500 script 13 sets `word0 = 10101`, so its RMF pages 1..10 are aliases
/// `10101001`..`10101010`; the 757/2 trace sets `word0 = 340201`.
pub fn voice_alias(base_word: u32, page_voice: u32) -> Option<u32> {
    base_word
        .checked_mul(VOICE_BASE_MULTIPLIER)?
        .checked_add(page_voice)
}

pub fn voice_play_se(bank_slot: i32) -> PlaySe {
    PlaySe {
        bank: bank_slot,
        id: VOICE_SEQUENCE_ID,

        packed: 0x2000_0000,
        positional: false,
        spatial: None,
        params: SeParams {
            p5: 0,
            p6: VOICE_P6,
            p7: VOICE_P7,
            p8: VOICE_P8,
        },
    }
}

/// One dialogue voice the message runtime asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceRequest {
    pub base: u32,

    pub page_voice: u32,

    pub alias: u32,
}

impl VoiceRequest {
    pub fn new(base: u32, page_voice: u32) -> Option<Self> {
        Some(Self {
            base,
            page_voice,
            alias: voice_alias(base, page_voice)?,
        })
    }
}

/// One voice request placed on the tick timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledVoice {
    pub tick: u64,
    pub order: usize,
    pub request: VoiceRequest,
}

/// A voice request that arrived for a tick the schedule had already run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateVoice {
    pub request: ScheduledVoice,
    pub reached: u64,
    pub behind: u64,
}

/// Tick-ordered voice requests. Same contract as
/// [`crate::se_schedule::SeSchedule`]: a late request is reported and still
/// played, at the tick the schedule reached.
#[derive(Debug, Clone)]
pub struct VoiceSchedule {
    sample_rate: u32,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,
    queue: Vec<ScheduledVoice>,
    cursor: usize,
    reached: u64,
    started: bool,
    late: Vec<LateVoice>,
}

impl VoiceSchedule {
    pub fn try_new(
        sample_rate: u32,
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
    ) -> Result<Self, ClockError> {
        tick_to_sample(1, sample_rate, tick_rate_numerator, tick_rate_denominator)?;
        Ok(Self {
            sample_rate,
            tick_rate_numerator,
            tick_rate_denominator,
            queue: Vec::new(),
            cursor: 0,
            reached: 0,
            started: false,
            late: Vec::new(),
        })
    }

    pub fn sample_of_tick(&self, tick: u64) -> Result<u64, ClockError> {
        tick_to_sample(
            tick,
            self.sample_rate,
            self.tick_rate_numerator,
            self.tick_rate_denominator,
        )
    }
    pub fn late(&self) -> &[LateVoice] {
        &self.late
    }
    pub fn pending(&self) -> &[ScheduledVoice] {
        self.queue.get(self.cursor..).unwrap_or_default()
    }
    pub fn reached(&self) -> u64 {
        self.reached
    }

    pub fn submit(&mut self, mut request: ScheduledVoice) -> Option<LateVoice> {
        let mut late = None;
        if self.started && request.tick < self.reached {
            let record = LateVoice {
                request,
                reached: self.reached,
                behind: self.reached - request.tick,
            };
            self.late.push(record);
            late = Some(record);
            request.tick = self.reached;
        }
        let position = self.queue[self.cursor..]
            .iter()
            .position(|held| held.tick > request.tick)
            .map_or(self.queue.len(), |offset| self.cursor + offset);
        self.queue.insert(position, request);
        late
    }

    /// Every request due at exactly `tick`, in submission order.
    pub fn due(&mut self, tick: u64) -> &[ScheduledVoice] {
        self.reached = if self.started {
            self.reached.max(tick)
        } else {
            tick
        };
        self.started = true;
        while self
            .queue
            .get(self.cursor)
            .is_some_and(|entry| entry.tick < tick)
        {
            self.cursor += 1;
        }
        let start = self.cursor;
        while self
            .queue
            .get(self.cursor)
            .is_some_and(|entry| entry.tick == tick)
        {
            self.cursor += 1;
        }
        self.queue.get(start..self.cursor).unwrap_or_default()
    }
}

/// The kind-3 containers a timeline may start, read before it runs.
///
/// The timeline never touches the disc, so every alias a run can reach is
/// resolved and read by its caller first — the same rule
/// [`crate::bgm_schedule::BgmLibrary`] follows for music.
#[derive(Debug, Clone, Default)]
pub struct VoiceLibrary {
    entries: Vec<(u32, Vec<u8>)>,
}

impl VoiceLibrary {
    pub fn new() -> Self {
        Self::default()
    }
    /// Install one alias, replacing an earlier container with the same alias.
    pub fn insert(&mut self, alias: u32, container: Vec<u8>) {
        match self.entries.iter().position(|(held, _)| *held == alias) {
            Some(index) => self.entries[index] = (alias, container),
            None => self.entries.push((alias, container)),
        }
    }
    pub fn container(&self, alias: u32) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(held, _)| *held == alias)
            .map(|(_, bytes)| bytes.as_slice())
    }
    pub fn aliases(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries.iter().map(|(alias, _)| *alias)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Why a voice request produced nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceRefusal {
    /// The alias is not in the kind-3 table, or its entry is empty.
    Unresolved { alias: u32, detail: String },
    /// The container parsed but `PlaySe` took no sequence slot.
    NoSequence { alias: u32 },
}

/// What one started voice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceStarted {
    pub alias: u32,
    /// The `Csd_` sequence slot it took.
    pub slot: usize,
    /// Sequence-record tempo, for a report that wants the note's own timing.
    pub tempo: u8,
}

/// The dialogue-voice channel: one `Csd_`/`Csm_` driver and one 48-voice SPU2
/// pool, fed one kind-3 container at a time.
///
/// **Deviation, stated.** The console has one SPU2 and one `Csm_` free-voice
/// ring shared by SE and streamed voices; this port gives the voice channel its
/// own [`Synth`] and [`Mixer`] so per-source diagnostics and per-source RMS
/// exist at all. The two agree while the combined voice count stays inside 48;
/// [`crate::timeline::AudioTimeline`] reports
/// `audio.voice_pool.combined_over_capacity` when it does not.
#[derive(Debug)]
pub struct VoiceStream {
    banks: SeBankSet,
    synth: Synth,
    mixer: Mixer,
    current: Option<VoiceStarted>,
    started: u64,
    cut: u64,
    refusals: Vec<VoiceRefusal>,
}

impl VoiceStream {
    pub fn new(block_frames: usize) -> Self {
        Self {
            banks: SeBankSet::new(),
            synth: Synth::new(),
            mixer: Mixer::new(VOICE_COUNT, block_frames),
            current: None,
            started: 0,
            cut: 0,
            refusals: Vec::new(),
        }
    }

    pub fn current(&self) -> Option<VoiceStarted> {
        self.current
    }

    pub fn set_speaker_mode(&mut self, mode: u8) {
        self.synth.speaker_mode = mode & 3;
    }
    pub fn started(&self) -> u64 {
        self.started
    }

    pub fn cut(&self) -> u64 {
        self.cut
    }
    pub fn refusals(&self) -> &[VoiceRefusal] {
        &self.refusals
    }
    /// The driver events of the frame in progress, in module order.
    pub fn events(&self) -> &[crate::sequencer::VoiceEvent] {
        self.synth.events()
    }
    pub fn sounding(&self) -> usize {
        self.mixer.sounding()
    }
    pub fn playing(&self) -> usize {
        self.synth.playing()
    }
    pub fn take_diagnostics(&mut self) -> Vec<crate::sequencer::Diagnostic> {
        self.synth.take_diagnostics()
    }

    fn record(&mut self, refusal: VoiceRefusal) {
        if self.refusals.len() < 1024 {
            self.refusals.push(refusal);
        }
    }

    pub fn start(&mut self, request: VoiceRequest, container: Vec<u8>) -> io::Result<bool> {
        if self.current.is_some() || self.synth.playing() > 0 {
            self.synth.stop_all(0);
            self.cut += 1;
        }
        self.current = None;

        let bank = match SeBank::load(
            VOICE_BANK_SLOT,
            format!("voice:{}", request.alias),
            container,
        ) {
            Ok(bank) => bank,
            Err(error) => {
                self.record(VoiceRefusal::Unresolved {
                    alias: request.alias,
                    detail: error.to_string(),
                });
                return Ok(false);
            }
        };
        self.banks = SeBankSet::new();
        self.banks.insert(bank);
        let started = self
            .synth
            .play_se(&self.banks, &voice_play_se(VOICE_BANK_SLOT))?;
        let Some(slot) = started else {
            self.record(VoiceRefusal::NoSequence {
                alias: request.alias,
            });
            return Ok(false);
        };
        let tempo = self.synth.sequence_info(slot).map_or(0, |info| info.tempo);
        self.current = Some(VoiceStarted {
            alias: request.alias,
            slot,
            tempo,
        });
        self.started += 1;
        Ok(true)
    }

    /// One engine frame: step the driver, apply its events and render `frames`
    /// samples into `out` (`2 * frames` long).
    pub fn render(&mut self, out: &mut [i16]) -> RenderStats {
        let events = self.synth.frame(&self.banks).to_vec();
        self.mixer.apply(&events);
        let stats = self.mixer.render(&self.banks, &mut self.synth, out);
        if self.synth.playing() == 0 && self.mixer.sounding() == 0 {
            self.current = None;
        }
        stats
    }

    /// Begin a frame before requests are applied, matching the SE loop: a stop
    /// pushes events of its own, so the buffer is cleared before them.
    pub fn begin_frame(&mut self) {
        self.synth.begin_frame();
    }

    pub fn snapshot(&self) -> VoiceStreamSnapshot {
        VoiceStreamSnapshot {
            banks: self.banks.clone(),
            synth: self.synth.clone(),
            mixer: self.mixer.clone(),
            current: self.current,
            started: self.started,
            cut: self.cut,
        }
    }

    pub fn restore(&mut self, snapshot: &VoiceStreamSnapshot) {
        self.banks = snapshot.banks.clone();
        self.synth = snapshot.synth.clone();
        self.mixer = snapshot.mixer.clone();
        self.current = snapshot.current;
        self.started = snapshot.started;
        self.cut = snapshot.cut;
    }
}

/// Restorable voice-channel state. Logical only: no device, queue or stream.
#[derive(Debug, Clone)]
pub struct VoiceStreamSnapshot {
    banks: SeBankSet,
    synth: Synth,
    mixer: Mixer,
    current: Option<VoiceStarted>,
    started: u64,
    cut: u64,
}

#[cfg(test)]
#[path = "../tests/unit/voice_schedule/tests.rs"]
mod tests;
