use crate::bank::{SeBank, SeBankSet};
use crate::clock::{ClockError, tick_to_sample};
use crate::mixer::{Mixer, RenderStats};
use crate::sequencer::{PlaySe, SEQUENCE_SLOTS, SeParams, Synth, VOICE_COUNT};
use crate::voice::{fold_u64, fold_usize};
use lycoris_core::digest::Digest;
use std::{io, sync::Arc};

pub const VOICE_KIND: u32 = 3;

pub const VOICE_BANK_SLOT: i32 = -1;

pub const VOICE_P6: u8 = 0x70;

pub const VOICE_P7: u8 = 0x40;

pub const VOICE_P8: i16 = 0;
/// A kind-3 container holds one sequence record, id 0.
pub const VOICE_SEQUENCE_ID: u32 = 0;

pub const VOICE_BASE_MULTIPLIER: u32 = 1000;
pub const VOICE_OPERATION_LIMIT: usize = 4096;
/// One source per sequence or residual hardware voice; this is a port resource
/// bound, not a claim that MA08's shared native allocator has been delivered.
pub const VOICE_SOURCE_LIMIT: usize = SEQUENCE_SLOTS + VOICE_COUNT;
pub const VOICE_SOURCE_BYTE_LIMIT: usize = 128 * 1024 * 1024;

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
    pub key: u32,
    pub params: SeParams,
}

impl VoiceRequest {
    pub fn new(base: u32, page_voice: u32) -> Option<Self> {
        Some(Self {
            base,
            page_voice,
            alias: voice_alias(base, page_voice)?,
            key: 0x2000_0000,
            params: voice_play_se(VOICE_BANK_SLOT).params,
        })
    }

    pub fn play_se(self) -> PlaySe {
        PlaySe {
            id: self.alias,
            packed: self.key,
            params: self.params,
            ..voice_play_se(VOICE_BANK_SLOT)
        }
    }
    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        for value in [
            self.base,
            self.page_voice,
            self.alias,
            self.key,
            self.params.p5 as u32,
            self.params.p6 as u32,
            self.params.p7 as u32,
            self.params.p8 as u32,
        ] {
            word(value);
        }
    }
}

/// One voice request placed on the tick timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledVoice {
    pub tick: u64,
    pub order: usize,
    pub request: VoiceRequest,
}

/// Producer identity remains unchanged when asset admission moves render time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceProducerStamp {
    pub tick: u64,
    pub order: usize,
    pub generation: u64,
    pub serial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceOperation {
    Play(VoiceRequest),
    Stop { key: u32, mask: u32, fade: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledVoiceOperation {
    pub tick: u64,
    pub producer: VoiceProducerStamp,
    pub operation: VoiceOperation,
}

impl ScheduledVoiceOperation {
    fn order_key(&self) -> (u64, u64, usize, u64) {
        (
            self.tick,
            self.producer.tick,
            self.producer.order,
            self.producer.serial,
        )
    }
}

impl VoiceProducerStamp {
    fn order_key(self) -> (u64, usize, u64) {
        (self.tick, self.order, self.serial)
    }
}

/// A voice request that arrived for a tick the schedule had already run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateVoice {
    pub request: ScheduledVoiceOperation,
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
    queue: Vec<ScheduledVoiceOperation>,
    cursor: usize,
    reached: u64,
    started: bool,
    late: Vec<LateVoice>,
    next_serial: u64,
    refused: u64,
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
            next_serial: 0,
            refused: 0,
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
    pub fn pending(&self) -> &[ScheduledVoiceOperation] {
        self.queue.get(self.cursor..).unwrap_or_default()
    }
    pub fn reached(&self) -> u64 {
        self.reached
    }

    pub fn refused(&self) -> u64 {
        self.refused
    }
    pub(crate) fn discard_from(&mut self, tick: u64) {
        self.queue.drain(..self.cursor);
        self.cursor = 0;
        self.queue
            .retain(|operation| operation.producer.tick < tick);
    }
    pub(crate) fn admission_floor(&self, producer: VoiceProducerStamp) -> u64 {
        self.pending()
            .iter()
            .filter(|operation| operation.producer.order_key() < producer.order_key())
            .map(|operation| operation.tick)
            .max()
            .unwrap_or(0)
    }
    pub(crate) fn producer_stamp(&mut self, tick: u64, order: usize) -> VoiceProducerStamp {
        let producer = VoiceProducerStamp {
            tick,
            order,
            generation: 0,
            serial: self.next_serial,
        };
        self.next_serial = self.next_serial.saturating_add(1);
        producer
    }
    pub fn submit(&mut self, request: ScheduledVoice) -> Option<LateVoice> {
        let producer = self.producer_stamp(request.tick, request.order);
        self.submit_operation(ScheduledVoiceOperation {
            tick: request.tick,
            producer,
            operation: VoiceOperation::Play(request.request),
        })
    }
    pub fn submit_operation(&mut self, mut request: ScheduledVoiceOperation) -> Option<LateVoice> {
        if self.cursor != 0 {
            self.queue.drain(..self.cursor);
            self.cursor = 0;
        }
        if self.queue.len() >= VOICE_OPERATION_LIMIT {
            self.refused = self.refused.saturating_add(1);
            return None;
        }
        let mut late = None;
        if self.started && request.tick < self.reached {
            let record = LateVoice {
                request,
                reached: self.reached,
                behind: self.reached - request.tick,
            };
            if self.late.len() < VOICE_OPERATION_LIMIT {
                self.late.push(record);
            }
            late = Some(record);
            request.tick = self.reached;
        }
        let position = self.queue[self.cursor..]
            .iter()
            .position(|held| held.order_key() > request.order_key())
            .map_or(self.queue.len(), |offset| self.cursor + offset);
        self.queue.insert(position, request);
        late
    }

    /// Due operations keep original producer order even at a displaced tick.
    pub fn due(&mut self, tick: u64) -> &[ScheduledVoiceOperation] {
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

    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        word(self.sample_rate);
        word(self.tick_rate_numerator);
        word(self.tick_rate_denominator);
        fold_u64(word, self.reached);
        word(u32::from(self.started));
        fold_usize(word, self.pending().len());
        for pending in self.pending() {
            fold_u64(word, pending.tick);
            fold_u64(word, pending.producer.tick);
            fold_usize(word, pending.producer.order);
            // The ordered list already records serial tie-breaking. Epoch and
            // serial values survive snapshots/inspection, but do not change
            // native PCM when a cold replay attaches to a different epoch.
            match pending.operation {
                VoiceOperation::Play(request) => {
                    word(0);
                    request.fold_future(word);
                }
                VoiceOperation::Stop { key, mask, fade } => {
                    word(1);
                    word(key);
                    word(mask);
                    word(fade);
                }
            }
        }
    }
}

/// The kind-3 containers a timeline may start, read before it runs.
///
/// The timeline never touches the disc, so every alias a run can reach is
/// resolved and read by its caller first — the same rule
/// [`crate::bgm_schedule::BgmLibrary`] follows for music.
#[derive(Debug, Clone, Default)]
pub struct VoiceLibrary {
    entries: Vec<(u32, Arc<[u8]>, [u8; 32])>,
}

pub(crate) type PreparedVoice = (Arc<[u8]>, [u8; 32]);

/// Only prepared/missing aliases named by pending operations; cloned bytes are
/// immutable Arc references, never another unbounded copy of the whole cache.
#[derive(Debug, Clone)]
pub(crate) struct VoiceLibrarySnapshot {
    entries: Vec<(u32, Option<PreparedVoice>)>,
}

impl VoiceLibrary {
    pub fn new() -> Self {
        Self::default()
    }
    /// Install one alias, replacing an earlier container with the same alias.
    pub fn insert(&mut self, alias: u32, container: Vec<u8>) {
        self.insert_prepared(alias, Self::prepare(container));
    }
    pub(crate) fn prepare(container: Vec<u8>) -> PreparedVoice {
        let mut hash = Digest::new();
        hash.update(&container);
        let identity = hash.finish();
        let container = Arc::from(container);
        (container, identity)
    }
    pub(crate) fn insert_prepared(&mut self, alias: u32, (container, identity): PreparedVoice) {
        match self.entries.iter().position(|(held, _, _)| *held == alias) {
            Some(index) => self.entries[index] = (alias, container, identity),
            None => self.entries.push((alias, container, identity)),
        }
    }
    pub(crate) fn prepared(&self, alias: u32) -> Option<PreparedVoice> {
        self.entries
            .iter()
            .find(|(held, _, _)| *held == alias)
            .map(|(_, bytes, identity)| (Arc::clone(bytes), *identity))
    }
    pub(crate) fn remove(&mut self, alias: u32) {
        self.entries.retain(|(held, _, _)| *held != alias);
    }
    pub fn container(&self, alias: u32) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(held, _, _)| *held == alias)
            .map(|(_, bytes, _)| bytes.as_ref())
    }
    pub fn identity(&self, alias: u32) -> Option<[u8; 32]> {
        self.entries
            .iter()
            .find(|(held, _, _)| *held == alias)
            .map(|(_, _, identity)| *identity)
    }
    pub(crate) fn snapshot_pending(&self, schedule: &VoiceSchedule) -> VoiceLibrarySnapshot {
        let mut entries = Vec::new();
        for pending in schedule.pending() {
            let VoiceOperation::Play(request) = pending.operation else {
                continue;
            };
            if entries.iter().any(|(alias, _)| *alias == request.alias) {
                continue;
            }
            let prepared = self
                .entries
                .iter()
                .find(|(alias, _, _)| *alias == request.alias)
                .map(|(_, bytes, identity)| (Arc::clone(bytes), *identity));
            entries.push((request.alias, prepared));
        }
        VoiceLibrarySnapshot { entries }
    }
    pub(crate) fn restore_pending(&mut self, snapshot: &VoiceLibrarySnapshot) {
        for (alias, prepared) in &snapshot.entries {
            let held = self.entries.iter().position(|(held, _, _)| held == alias);
            match (held, prepared) {
                (Some(index), Some((bytes, identity))) => {
                    self.entries[index] = (*alias, Arc::clone(bytes), *identity)
                }
                (None, Some((bytes, identity))) => {
                    self.entries.push((*alias, Arc::clone(bytes), *identity))
                }
                (Some(index), None) => {
                    self.entries.remove(index);
                }
                (None, None) => {}
            }
        }
    }
    pub(crate) fn fold_pending(&self, schedule: &VoiceSchedule, word: &mut dyn FnMut(u32)) {
        for pending in schedule.pending() {
            if let VoiceOperation::Play(request) = pending.operation {
                let identity = self.identity(request.alias);
                word(u32::from(identity.is_some()));
                if let Some(identity) = identity {
                    for bytes in identity.chunks_exact(4) {
                        word(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
                    }
                }
            }
        }
    }
    pub fn aliases(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries.iter().map(|(alias, _, _)| *alias)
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
    Unresolved {
        alias: u32,
        detail: String,
    },
    /// The container parsed but `PlaySe` took no sequence slot.
    NoSequence {
        alias: u32,
    },
    SourceCapacity {
        alias: u32,
        detail: String,
    },
}

/// What one started voice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceStarted {
    pub alias: u32,
    /// The `Csd_` sequence slot it took.
    pub slot: usize,
    /// Sequence-record tempo, for a report that wants the note's own timing.
    pub tempo: u8,
    pub bank: usize,
    pub key: u32,
    pub params: SeParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceSource {
    pub alias: u32,
    pub bank: usize,
    pub identity: [u8; 32],
}

/// Bounded, device-free inspection of sources, native admissions and tails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceStreamInspection {
    pub sources: Vec<VoiceSource>,
    pub admissions: Vec<VoiceStarted>,
    pub sequences: Vec<(usize, crate::sequencer::SequenceInfo)>,
    pub sounding: usize,
    pub source_index_capacity: usize,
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
    live: Vec<VoiceStarted>,
    sources: Vec<VoiceSource>,
    started: u64,
    cut: u64,
    refusals: Vec<VoiceRefusal>,
}

impl VoiceStream {
    pub fn new(block_frames: usize) -> Self {
        let mut banks = SeBankSet::new();
        banks.isolate_file_programs();
        Self {
            banks,
            synth: Synth::new(),
            mixer: Mixer::new(VOICE_COUNT, block_frames),
            current: None,
            live: Vec::new(),
            sources: Vec::new(),
            started: 0,
            cut: 0,
            refusals: Vec::new(),
        }
    }

    pub fn current(&self) -> Option<VoiceStarted> {
        self.current
    }
    pub fn live(&self) -> &[VoiceStarted] {
        &self.live
    }
    pub fn sources(&self) -> &[VoiceSource] {
        &self.sources
    }
    pub fn source_index_capacity(&self) -> usize {
        self.banks.index_capacity()
    }
    pub fn inspection(&self) -> VoiceStreamInspection {
        VoiceStreamInspection {
            sources: self.sources.clone(),
            admissions: self.live.clone(),
            sequences: (0..SEQUENCE_SLOTS)
                .filter_map(|slot| self.synth.sequence_info(slot).map(|info| (slot, info)))
                .collect(),
            sounding: self.sounding(),
            source_index_capacity: self.source_index_capacity(),
        }
    }
    pub fn sequence_info(&self, slot: usize) -> Option<crate::sequencer::SequenceInfo> {
        self.synth.sequence_info(slot)
    }
    pub fn stop(&mut self, key: u32, mask: u32, fade: u32) -> usize {
        let matched = self.synth.stop_se(key, mask, fade);
        self.cut = self.cut.saturating_add(matched as u64);
        matched
    }

    fn collect_sources(&mut self) {
        self.live.retain(|voice| {
            self.synth.sequence_info(voice.slot).is_some_and(|info| {
                info.bank == voice.bank && info.key == (voice.key | 0x8000_0000)
            })
        });
        self.sources.retain(|source| {
            if self.synth.references_bank(source.bank) || self.mixer.references_bank(source.bank) {
                true
            } else {
                self.banks.release_file_index(source.bank);
                false
            }
        });
        self.current = self.live.last().copied();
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
        let mut hash = Digest::new();
        hash.update(&container);
        self.start_prepared(request, container, hash.finish())
    }

    pub(crate) fn start_prepared(
        &mut self,
        request: VoiceRequest,
        container: Vec<u8>,
        identity: [u8; 32],
    ) -> io::Result<bool> {
        self.collect_sources();
        let bank_index = if let Some(source) = self
            .sources
            .iter()
            .find(|source| source.alias == request.alias && source.identity == identity)
        {
            let bank = source.bank;
            self.banks
                .select_file_index(VOICE_BANK_SLOT, request.alias, bank);
            bank
        } else {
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
            let bank = match self.banks.insert_file_incarnation(
                VOICE_BANK_SLOT,
                request.alias,
                bank,
                VOICE_SOURCE_LIMIT,
                VOICE_SOURCE_BYTE_LIMIT,
            ) {
                Ok(bank) => bank,
                Err(error) => {
                    self.record(VoiceRefusal::SourceCapacity {
                        alias: request.alias,
                        detail: error.to_string(),
                    });
                    return Ok(false);
                }
            };
            self.sources.push(VoiceSource {
                alias: request.alias,
                bank,
                identity,
            });
            bank
        };
        let started = match self.synth.play_se(&self.banks, &request.play_se()) {
            Ok(started) => started,
            Err(error) => {
                self.record(VoiceRefusal::Unresolved {
                    alias: request.alias,
                    detail: error.to_string(),
                });
                self.collect_sources();
                return Ok(false);
            }
        };
        let Some(slot) = started else {
            self.record(VoiceRefusal::NoSequence {
                alias: request.alias,
            });
            self.collect_sources();
            return Ok(false);
        };
        let tempo = self.synth.sequence_info(slot).map_or(0, |info| info.tempo);
        let voice = VoiceStarted {
            alias: request.alias,
            slot,
            tempo,
            bank: bank_index,
            key: request.key,
            params: request.params,
        };
        // A slot may be reused for the same source/key. Its previous admission
        // is displaced even though those descriptor fields compare equal.
        self.live.retain(|previous| previous.slot != slot);
        self.live.push(voice);
        self.current = Some(voice);
        self.started += 1;
        Ok(true)
    }

    /// One engine frame: step the driver, apply its events and render `frames`
    /// samples into `out` (`2 * frames` long).
    pub fn render(&mut self, out: &mut [i16]) -> RenderStats {
        let events = self.synth.frame(&self.banks).to_vec();
        self.mixer.apply(&events);
        let stats = self.mixer.render(&self.banks, &mut self.synth, out);
        self.collect_sources();
        stats
    }

    pub fn future_digest(&self) -> String {
        let mut hash = Digest::new();
        hash.update(b"lycoris-voice-stream-future-v1");
        self.fold_future(&mut |value| hash.update(&value.to_le_bytes()));
        hash.finish_hex()
    }

    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        fold_usize(word, self.banks.index_capacity());
        // Index order is stable; HashMap iteration and memory addresses never enter.
        for index in 0..self.banks.index_capacity() {
            let source = self.sources.iter().find(|source| source.bank == index);
            word(u32::from(source.is_some()));
            if let Some(source) = source {
                word(source.alias);
                fold_usize(word, source.bank);
                for bytes in source.identity.chunks_exact(4) {
                    word(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
                }
                word(u32::from(
                    self.banks.file_index(VOICE_BANK_SLOT, source.alias) == Some(index),
                ));
            }
        }
        fold_usize(word, self.live.len());
        for voice in &self.live {
            word(voice.alias);
            fold_usize(word, voice.slot);
            fold_usize(word, voice.bank);
            word(voice.tempo as u32);
            word(voice.key);
            for value in [
                voice.params.p5 as u32,
                voice.params.p6 as u32,
                voice.params.p7 as u32,
                voice.params.p8 as u32,
            ] {
                word(value);
            }
        }
        self.synth.fold_future(word);
        self.mixer.fold_future(word);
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
            live: self.live.clone(),
            sources: self.sources.clone(),
            started: self.started,
            cut: self.cut,
            refusals: self.refusals.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: &VoiceStreamSnapshot) {
        self.banks = snapshot.banks.clone();
        self.synth = snapshot.synth.clone();
        self.mixer = snapshot.mixer.clone();
        self.current = snapshot.current;
        self.live = snapshot.live.clone();
        self.sources = snapshot.sources.clone();
        self.started = snapshot.started;
        self.cut = snapshot.cut;
        self.refusals = snapshot.refusals.clone();
    }
}

/// Restorable voice-channel state. Logical only: no device, queue or stream.
#[derive(Debug, Clone)]
pub struct VoiceStreamSnapshot {
    banks: SeBankSet,
    synth: Synth,
    mixer: Mixer,
    current: Option<VoiceStarted>,
    live: Vec<VoiceStarted>,
    sources: Vec<VoiceSource>,
    started: u64,
    cut: u64,
    refusals: Vec<VoiceRefusal>,
}

#[cfg(test)]
#[path = "../tests/unit/voice_schedule/tests.rs"]
pub(crate) mod tests;
