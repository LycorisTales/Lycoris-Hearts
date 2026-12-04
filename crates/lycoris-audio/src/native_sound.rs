//! One source-qualified Csd/Csm service and its two physical SPU2 cores.
//!
//! EE management, sound handles, and synthesized PCM share the existing IOP
//! credits. Reverb DMA advances in IOP cycles while the frame thread waits;
//! hardware voices and effect sampling continue throughout that wait.
use crate::{
    bank::{SeBank, SeBankSet},
    mixer::Mixer,
    reverb::{EffectWrite, QualifiedReverbProfile, ReverbCore, effect_output_levels},
    sequencer::{PlaySe, SeParams, Synth, VoiceEvent},
};
use lycoris_engine::{
    bgm_service::BgmClockCredit,
    native_sound::{
        NativeBankLoad, NativeReverbWrite, NativeSePlay, NativeSoundBankAdmission,
        NativeSoundBankRecovery, NativeSoundCommand, NativeSoundPcm, NativeSoundProfile,
        NativeSoundReceipt, NativeSoundStep, NativeSoundWork, RECORDING_LANES, RoomParameters,
        SE_ADMIN_ROWS, SOUND_WORK_LIMIT, StampedNativeReverbWrite,
    },
};
use std::{collections::BTreeMap, io, mem, sync::Arc};

const VOICES: usize = 48;
const BANKS: usize = 64;
const IOP_CYCLES_PER_SAMPLE: u32 = 768;
const DMA_CYCLES_PER_HALFWORD: u32 = 24;
#[cfg(test)]
const MAX_WORK_HALFWORDS: u32 = 49_184;

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text.into())
}

/// The five event banks and four programs whose crowd vocals the language
/// route classifies as speech (lycoris-session-assets' native_sound_banks).
const VOCAL_BANKS: [u32; 5] = [515060, 654040, 658040, 658060, 658070];
const VOCAL_PROGRAMS: [u16; 4] = [4133, 4134, 4135, 4136];

/// Which of a binding's voices are speech, for the listener's Voices gain.
/// The families are the ones the spoken-language route selects: battle voice
/// banks (kinds 0/4 in slots 1..=7), PlaySe -1/-2/-3 file vocals and page
/// dialogue (kinds 1..=3), and the crowd-vocal programs of the event banks.
#[serde_with::serde_as]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
enum Speech {
    None,
    All,
    /// Zone bodies of the vocal programs, by byte offset into the bank.
    Bodies(#[serde_as(as = "lycoris_core::snapshot::Shared")] Arc<[usize]>),
}

impl Speech {
    fn classify(admission: &NativeSoundBankAdmission, bank: &SeBank) -> Self {
        let (slot, kind) = (admission.slot, admission.kind);
        if matches!(kind, 0 | 4) && matches!(slot, 1..=7) || matches!(kind, 1..=3) && slot < 0 {
            return Self::All;
        }
        if kind != 5 || !VOCAL_BANKS.contains(&admission.alias) {
            return Self::None;
        }
        let bodies = VOCAL_PROGRAMS
            .iter()
            .filter_map(|program| bank.program(*program))
            .flat_map(|program| program.zones.iter().filter_map(|zone| zone.sample_offset))
            .collect::<Vec<_>>();
        Self::Bodies(bodies.into())
    }

    fn covers(&self, body_start: usize) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Bodies(bodies) => bodies.contains(&body_start),
        }
    }
}

/// The dry shares of one credit's main bus that the listener handles apart:
/// speech for the Voices gain, world sounds for HD haptics.
struct ListenerShares {
    speech: Vec<[i16; 2]>,
    felt: Vec<[i16; 2]>,
}

/// A share that stayed silent all credit is not delivered.
fn silent_or(share: Vec<[i16; 2]>) -> Option<Arc<[[i16; 2]]>> {
    share
        .iter()
        .any(|frame| *frame != [0, 0])
        .then(|| share.into())
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Binding {
    slot: i32,
    kind: u8,
    alias: u32,
    index: usize,
    hash: [u8; 32],
    source_hash: [u8; 32],
    /// Immutable file preparation may precede its genuine service wake.
    /// Retain the source until that selected request is actually attempted.
    pending_play: bool,
    /// Derived from the bound bytes; listener-only, so never folded.
    speech: Speech,
}

impl Binding {
    fn selected(&self, banks: &SeBankSet) -> bool {
        if self.slot >= 0 {
            banks.index_of_slot(self.slot) == Some(self.index)
        } else {
            banks.file_index(self.slot, self.alias) == Some(self.index)
        }
    }
}

fn effective_bank_identity(bytes: &Arc<Vec<u8>>, admission: &NativeSoundBankAdmission) -> [u8; 32] {
    let mut hash = lycoris_core::digest::Digest::new();
    // Preserve the composed identity schema while reusing the actual byte
    // hash already proved for this immutable allocation during admission.
    hash.update(&lycoris_engine::native_sound::bank_content_sha256(bytes));
    hash.update(&[u8::from(admission.vocal.is_some())]);
    if let Some(vocal) = &admission.vocal {
        hash.update(&vocal.content_sha256);
        hash.update(&(vocal.programs.len() as u32).to_le_bytes());
        for program in vocal.programs.iter() {
            hash.update(&program.to_le_bytes());
        }
    }
    hash.finish()
}

/// A file vocal or line missing from a recording lane remains silent there.
/// It never falls back to the primary spoken language. Ordinary SE shares
/// original banks.
fn keeps_silent(
    admission: &NativeSoundBankAdmission,
    lane: Option<usize>,
    container: bool,
) -> bool {
    lane.is_some() && admission.slot < 0 && matches!(admission.kind, 1..=3) && !container
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct DeferredPlay {
    serial: u64,
    admin: u64,
    request: NativeSePlay,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct DeferredBankLoad {
    serial: u64,
    request: NativeBankLoad,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct SoundLane {
    banks: SeBankSet,
    bindings: Vec<Binding>,
    synth: Synth,
    mixer: Mixer,
    cores: [ReverbCore; 2],
    /// Handle incarnation -> physical sequence slot. Sequence replacement is
    /// qualified by this map, not by a repeated packed EE identity.
    handles: BTreeMap<i32, usize>,
    pending_events: Vec<VoiceEvent>,
    /// File sources (bank, alias) whose admission answered "no body": the
    /// sound-data lookup failed. Held only while a queued Play still names one;
    /// that Play retires with no handle.
    absent_files: Vec<(i32, u32)>,
    /// Sequence slots a world sound started, and the voices they keyed on,
    /// for the haptic share. Listener-only: no voice or sample depends on them.
    #[serde(default)]
    world_sequences: Vec<bool>,
    #[serde(default)]
    world_voices: u64,
}

impl SoundLane {
    /// `lane` is the recording lane this one renders; `None` is the main lane.
    fn selected_admission(
        &self,
        admission: &NativeSoundBankAdmission,
        lane: Option<usize>,
    ) -> bool {
        let bytes = lane
            .and_then(|lane| admission.alternates.get(lane)?.as_ref())
            .filter(|value| value.programs.is_empty())
            .map_or(&admission.bytes, |value| &value.bytes);
        let hash = effective_bank_identity(bytes, admission);
        self.selected_binding(admission, hash).is_some()
    }

    /// The binding whose body is already selected for this admission.
    fn selected_binding(
        &self,
        admission: &NativeSoundBankAdmission,
        hash: [u8; 32],
    ) -> Option<usize> {
        let key_alias = if admission.slot >= 0 {
            0
        } else {
            admission.alias
        };
        self.bindings.iter().position(|old| {
            old.slot == admission.slot
                && (old.slot >= 0 || old.alias == key_alias)
                && old.kind == admission.kind
                && old.alias == admission.alias
                && old.hash == hash
                && old.selected(&self.banks)
        })
    }

    /// Whether [`Self::bind`] would leave this lane exactly as it is.
    fn binds_unchanged(
        &self,
        admission: &NativeSoundBankAdmission,
        lane: Option<usize>,
        deferred: &[DeferredPlay],
    ) -> bool {
        let alternate = lane.and_then(|lane| admission.alternates.get(lane)?.as_ref());
        let secondary_bytes = alternate.filter(|value| value.programs.is_empty());
        if keeps_silent(admission, lane, secondary_bytes.is_some()) {
            return true;
        }
        let bytes = secondary_bytes.map_or(&admission.bytes, |value| &value.bytes);
        let hash = effective_bank_identity(bytes, admission);
        let Some(selected) = self.selected_binding(admission, hash) else {
            return false;
        };
        // A replaced incarnation is collected only by the next bind, so a lane
        // still holding one would change.
        let collectable = self
            .bindings
            .iter()
            .any(|binding| self.collectable(binding, deferred, None));
        self.bindings[selected].pending_play == (admission.slot < 0) && !collectable
    }

    fn new(profile: Arc<QualifiedReverbProfile>) -> io::Result<Self> {
        let mut synth = Synth::new();
        synth.set_qualified_reverb(true);
        let mut banks = SeBankSet::new();
        banks.isolate_file_programs();
        let mut lane = Self {
            banks,
            bindings: Vec::new(),
            synth,
            mixer: Mixer::new(VOICES, 800),
            cores: [
                ReverbCore::new(profile.clone(), 0)?,
                ReverbCore::new(profile, 1)?,
            ],
            handles: BTreeMap::new(),
            pending_events: Vec::new(),
            absent_files: Vec::new(),
            world_sequences: Vec::new(),
            world_voices: 0,
        };
        for core in &mut lane.cores {
            // Sound-module init: HALL, depth zero until the
            // fifty driver-wake countdown publishes EVOL. Clear preserves
            // sample phase/FIR histories just as later room writes do.
            core.apply(EffectWrite::Enable(false))?;
            core.apply(EffectWrite::ClearWorkArea { mode: 5 })?;
            core.apply(EffectWrite::SetEffectAttr {
                mode: 5,
                depth: [0; 2],
                delay: 0,
                feedback: 0,
            })?;
            core.apply(EffectWrite::Enable(true))?;
        }
        Ok(lane)
    }

    fn bind(
        &mut self,
        admission: &NativeSoundBankAdmission,
        lane: Option<usize>,
        deferred: &[DeferredPlay],
    ) -> io::Result<()> {
        let alternate = lane.and_then(|lane| admission.alternates.get(lane)?.as_ref());
        // A whole spoken container (battle voice, file vocal, dialogue) or the
        // classified vocal programs of an event bank (non-empty `programs`).
        let secondary_bytes = alternate.filter(|value| value.programs.is_empty());
        let secondary_vocal = alternate.filter(|value| !value.programs.is_empty());
        if keeps_silent(admission, lane, secondary_bytes.is_some()) {
            return Ok(());
        }
        let bytes =
            secondary_bytes.map_or_else(|| admission.bytes.clone(), |value| value.bytes.clone());
        let hash = effective_bank_identity(&bytes, admission);
        if let Some(selected) = self.selected_binding(admission, hash) {
            self.bindings[selected].pending_play = admission.slot < 0;
            self.collect_banks(deferred, None);
            return Ok(());
        }
        self.collect_banks(
            deferred,
            (admission.slot < 0).then_some((admission.slot, admission.alias)),
        );
        let mut bank = SeBank::load_shared(
            admission.slot,
            format!("native:{}/{}", admission.kind, admission.alias),
            bytes,
        )?;
        let vocal = if secondary_bytes.is_some() {
            None
        } else {
            secondary_vocal.or(admission.vocal.as_ref())
        };
        if let Some(vocal) = vocal {
            let other = SeBank::load_shared(
                admission.slot,
                "selected native vocals",
                vocal.bytes.clone(),
            )?;
            bank.replace_voice_programs(&other, &vocal.programs)?;
        }
        let index = if admission.slot < 0 {
            self.banks.insert_file_incarnation(
                admission.slot,
                admission.alias,
                bank,
                BANKS,
                SOUND_WORK_LIMIT,
            )?
        } else {
            self.banks
                .insert_resident_incarnation(bank, BANKS, SOUND_WORK_LIMIT)?
        };
        let speech = self
            .banks
            .bank(index)
            .map_or(Speech::None, |bank| Speech::classify(admission, bank));
        self.bindings.push(Binding {
            slot: admission.slot,
            kind: admission.kind,
            alias: admission.alias,
            index,
            hash,
            source_hash: admission.content_sha256,
            pending_play: admission.slot < 0,
            speech,
        });
        Ok(())
    }

    /// Whether an admission's collection releases `binding`'s bank.
    fn collectable(
        &self,
        binding: &Binding,
        deferred: &[DeferredPlay],
        replacement: Option<(i32, u32)>,
    ) -> bool {
        let selected = binding.selected(&self.banks);
        let superseded = replacement == Some((binding.slot, binding.alias));
        let reserved = selected && binding.pending_play && !superseded;
        let requested = selected
            && !superseded
            && deferred.iter().any(|play| {
                play.request.bank == binding.slot
                    && (binding.slot >= 0 || play.request.id == binding.alias)
            });
        // The transient TAP pool queries its four handles and clears
        // completed holders before admitting the next body. File aliases
        // are not permanent residents. Collect at admission, retaining
        // physical ADPCM/ADSR tails and pending KON packets independently
        // of sequence EOS. A superseding immutable admission replaces the
        // same selection; its queued requests will use the newly selected
        // incarnation.
        (binding.slot < 0 || !selected)
            && !reserved
            && !requested
            && !self.synth.references_bank(binding.index)
            && !self.mixer.references_bank(binding.index)
            && !self.pending_events.iter().any(|event| {
                matches!(event, VoiceEvent::KeyOn { key, .. } if key.body_bank == binding.index)
            })
    }

    fn collect_banks(&mut self, deferred: &[DeferredPlay], replacement: Option<(i32, u32)>) {
        let obsolete = self
            .bindings
            .iter()
            .filter(|binding| self.collectable(binding, deferred, replacement))
            .map(|binding| binding.index)
            .collect::<Vec<_>>();
        for index in &obsolete {
            self.banks.release_file_index(*index);
        }
        self.bindings
            .retain(|binding| !obsolete.contains(&binding.index));
    }

    fn prepared(&self, request: NativeSePlay) -> bool {
        if request.bank < 0 {
            self.banks.file_index(request.bank, request.id).is_some() || self.absent_file(request)
        } else {
            self.banks.index_of_slot(request.bank).is_some()
        }
    }

    /// A selected body always wins; the mark answers only a source with none.
    fn absent_file(&self, request: NativeSePlay) -> bool {
        request.bank < 0
            && self.banks.file_index(request.bank, request.id).is_none()
            && self.absent_files.contains(&(request.bank, request.id))
    }

    fn mark_absent(&mut self, bank: i32, alias: u32) -> io::Result<()> {
        if !matches!(bank, -3..=-1) {
            return Err(invalid("only a file sound source can be absent"));
        }
        if self.absent_files.contains(&(bank, alias)) {
            return Ok(());
        }
        if self.absent_files.len() >= SE_ADMIN_ROWS {
            return Err(invalid(
                "absent native file sources exceed their administration domain",
            ));
        }
        self.absent_files.push((bank, alias));
        Ok(())
    }

    /// Absent marks live only while a queued Play still names them, the way
    /// a file incarnation is reserved only for its pending attempt.
    fn retain_absent(&mut self, deferred: &[DeferredPlay]) {
        self.absent_files.retain(|&(bank, alias)| {
            deferred
                .iter()
                .any(|play| play.request.bank == bank && play.request.id == alias)
        });
    }

    fn finish_preparation(&mut self, request: NativeSePlay) {
        if request.bank < 0 {
            if let Some(index) = self.banks.file_index(request.bank, request.id) {
                if let Some(binding) = self.bindings.iter_mut().find(|held| held.index == index) {
                    binding.pending_play = false;
                }
            }
        }
    }

    fn play(&mut self, request: NativeSePlay, native_handle: i32) -> io::Result<bool> {
        if !self.prepared(request) || self.absent_file(request) {
            return Ok(false);
        }
        // Allocation refusal is also a genuine request attempt. It must not
        // turn a completed preparation into a permanent file reservation.
        self.finish_preparation(request);
        let play = PlaySe {
            bank: request.bank,
            id: request.id,
            packed: request.packed,
            positional: request.positional,
            spatial: request.spatial,
            params: SeParams {
                p5: request.params.p5,
                p6: request.params.p6,
                p7: request.params.p7,
                p8: request.params.p8,
            },
        };
        if let Some(slot) = self
            .synth
            .play_native_se(&self.banks, &play, request.reverb)?
        {
            self.handles.retain(|_, old| *old != slot);
            self.handles.insert(native_handle, slot);
            if self.world_sequences.len() <= slot {
                self.world_sequences.resize(slot + 1, false);
            }
            self.world_sequences[slot] = request.in_world;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn live_slot(&self, handle: i32) -> Option<usize> {
        let slot = *self.handles.get(&handle)?;
        self.synth.native_handle_active(slot).then_some(slot)
    }
    fn stop(&mut self, handle: i32, fade: u16) -> io::Result<()> {
        if let Some(slot) = self.live_slot(handle) {
            self.synth.stop_native_se(slot, fade)?;
            if fade == 0 {
                self.handles.remove(&handle);
            }
        }
        Ok(())
    }
    fn stack(&mut self, handle: i32, pushed: bool, fade: u16) -> io::Result<()> {
        if let Some(slot) = self.live_slot(handle) {
            self.synth.stack_native_se(slot, pushed, fade)?;
        }
        Ok(())
    }
    fn begin_frame(&mut self) {
        self.synth.begin_frame();
        let events = self.synth.frame(&self.banks);
        self.pending_events.extend_from_slice(events);
    }
    fn publish_frame(&mut self) {
        for event in &self.pending_events {
            if let VoiceEvent::KeyOn {
                voice, sequence, ..
            } = *event
                && voice < 64
            {
                let world = self.world_sequences.get(sequence).copied().unwrap_or(false);
                self.world_voices =
                    (self.world_voices & !(1 << voice)) | (u64::from(world) << voice);
            }
        }
        self.mixer.apply(&self.pending_events);
        self.pending_events.clear();
        self.handles
            .retain(|_, slot| self.synth.native_handle_active(*slot));
        // Voices start only here, so the speech and world slots are settled
        // until the next publication.
        let mut speech = 0u64;
        let mut world = 0u64;
        for (index, voice) in self.mixer.voices().iter().enumerate().take(64) {
            let Some(voice) = voice else { continue };
            let key = voice.key();
            if self
                .bindings
                .iter()
                .find(|binding| binding.index == key.body_bank)
                .is_some_and(|binding| binding.speech.covers(key.body_start))
            {
                speech |= 1 << index;
            } else if self.world_voices & (1 << index) != 0 {
                world |= 1 << index;
            }
        }
        self.mixer.set_speech_mask(speech);
        self.mixer.set_haptic_mask(world);
    }
    /// One driver sample and the dry speech and world shares already inside it.
    fn render_sample(&mut self, wet_mask: bool) -> io::Result<([i16; 2], [[i16; 2]; 2])> {
        let buses = self.mixer.render_buses(&self.banks, &mut self.synth, 1)?;
        let clamp = |value: i32| value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let speech = [clamp(buses.speech[0]), clamp(buses.speech[1])];
        let felt = [clamp(buses.haptic[0]), clamp(buses.haptic[1])];
        let mut output = [buses.dry[0], buses.dry[1]];
        for core in 0..2 {
            let input = if wet_mask {
                [buses.wet[core][0], buses.wet[core][1]]
            } else {
                [0; 2]
            };
            let wet = self.cores[core].process(input);
            for channel in 0..2 {
                output[channel] = output[channel].saturating_add(wet[channel]);
            }
        }
        Ok((output.map(clamp), [speech, felt]))
    }
    /// [`Self::render_sample`] for `frames` consecutive samples, while no
    /// voice, bank, effect register or wet mask changes in between: one
    /// mixer pass per mixer block instead of one per sample.
    fn render_block(
        &mut self,
        wet_mask: bool,
        frames: usize,
        pcm: &mut Vec<[i16; 2]>,
        mut shares: Option<&mut ListenerShares>,
    ) -> io::Result<()> {
        let clamp = |value: i32| value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let mut left = frames;
        while left != 0 {
            let chunk = left.min(self.mixer.block_frames());
            let buses = self
                .mixer
                .render_buses(&self.banks, &mut self.synth, chunk)?;
            let taps = [self.cores[0].taps(), self.cores[1].taps()];
            for frame in 0..chunk {
                let at = frame * 2;
                if let Some(shares) = shares.as_deref_mut() {
                    shares
                        .speech
                        .push([clamp(buses.speech[at]), clamp(buses.speech[at + 1])]);
                    shares
                        .felt
                        .push([clamp(buses.haptic[at]), clamp(buses.haptic[at + 1])]);
                }
                let mut output = [buses.dry[at], buses.dry[at + 1]];
                for core in 0..2 {
                    let input = if wet_mask {
                        [buses.wet[core][at], buses.wet[core][at + 1]]
                    } else {
                        [0; 2]
                    };
                    let wet = self.cores[core].process_with(&taps[core], input);
                    for channel in 0..2 {
                        output[channel] = output[channel].saturating_add(wet[channel]);
                    }
                }
                pcm.push(output.map(clamp));
            }
            left -= chunk;
        }
        Ok(())
    }
    fn sounding(&self) -> [u8; 2] {
        let mut result = [0; 2];
        for voice in self.mixer.voices().iter().flatten() {
            let kind = self
                .bindings
                .iter()
                .find(|binding| binding.index == voice.key().body_bank)
                .map_or(0, |binding| binding.kind);
            result[usize::from(kind == 3)] += 1;
        }
        result
    }
    fn retained_bytes(&self) -> usize {
        self.retained_bytes_beside_bodies()
            + self.banks.bodies().map(|body| body.len()).sum::<usize>()
    }
    /// Whether this lane holds the bank body allocation `body`.
    fn holds_body(&self, body: &Arc<Vec<u8>>) -> bool {
        self.banks.bodies().any(|held| Arc::ptr_eq(held, body))
    }
    /// [`Self::retained_bytes`] without the bank bodies, which a recording
    /// lane may share with another lane.
    fn retained_bytes_beside_bodies(&self) -> usize {
        mem::size_of::<Self>()
            + self.banks.retained_bytes_beside_bodies()
            + self.synth.retained_bytes()
            + self.mixer.retained_bytes()
            + self
                .cores
                .iter()
                .map(ReverbCore::retained_bytes)
                .sum::<usize>()
            + self.bindings.capacity() * mem::size_of::<Binding>()
            + self.pending_events.capacity() * mem::size_of::<VoiceEvent>()
            + self.handles.len() * (mem::size_of::<(i32, usize)>() + 32)
            + self.absent_files.capacity() * mem::size_of::<(i32, u32)>()
    }
    fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        self.banks.fold_future(word);
        self.synth.fold_future(word);
        self.mixer.fold_future(word);
        for core in &self.cores {
            core.fold_future(word);
        }
        word(self.bindings.len() as u32);
        for binding in &self.bindings {
            word(binding.slot as u32);
            word(u32::from(binding.kind));
            word(binding.alias);
            crate::voice::fold_usize(word, binding.index);
            for bytes in binding
                .hash
                .as_chunks::<4>()
                .0
                .iter()
                .chain(binding.source_hash.as_chunks::<4>().0)
            {
                word(u32::from_le_bytes(*bytes));
            }
            word(u32::from(binding.pending_play));
        }
        word(self.handles.len() as u32);
        for (handle, slot) in &self.handles {
            word(*handle as u32);
            crate::voice::fold_usize(word, *slot);
        }
        // Pending events have already changed Synth but await Csm's real KON
        // fence. Their full register values are required to restore that cut.
        word(self.pending_events.len() as u32);
        for event in &self.pending_events {
            fold_event(*event, word);
        }
        // Folded only when present, so every digest without an absent file
        // source keeps its existing value.
        if !self.absent_files.is_empty() {
            word(0x4142_534e);
            word(self.absent_files.len() as u32);
            for &(bank, alias) in &self.absent_files {
                word(bank as u32);
                word(alias);
            }
        }
    }

    /// Extents a loaded lane must keep before any sample indexes them.
    fn validate_restored(&self) -> io::Result<()> {
        for core in &self.cores {
            core.validate_restored()?;
        }
        self.validate_bindings()
    }

    fn validate_bindings(&self) -> io::Result<()> {
        if self.bindings.len() > BANKS
            || self.banks.index_capacity() > BANKS
            || self.bindings.iter().enumerate().any(|(ordinal, binding)| {
                binding.index >= BANKS
                    || self.banks.bank(binding.index).is_none()
                    || (binding.pending_play && binding.slot >= 0)
                    || self.bindings[..ordinal]
                        .iter()
                        .any(|old| old.index == binding.index)
            })
            || self.absent_files.len() > SE_ADMIN_ROWS
            || self
                .absent_files
                .iter()
                .enumerate()
                .any(|(ordinal, entry)| {
                    !matches!(entry.0, -3..=-1) || self.absent_files[..ordinal].contains(entry)
                })
        {
            return Err(invalid(
                "native sound bank reservations exceed their retained domain",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct DmaClear {
    core: u8,
    descriptor: u8,
    phase: u8,
    remaining_cycles: u32,
}
impl DmaClear {
    fn launch(core: u8) -> (Self, NativeReverbWrite) {
        (
            Self {
                core,
                descriptor: 0,
                phase: 0,
                remaining_cycles: 277 * DMA_CYCLES_PER_HALFWORD,
            },
            NativeReverbWrite::ClearWorkRange {
                offset: 0,
                halfwords: 277,
            },
        )
    }
    fn complete_phase(&mut self) -> (Option<NativeReverbWrite>, bool) {
        if self.descriptor < 96 && self.phase == 0 {
            self.phase = 1;
            self.remaining_cycles = 235 * DMA_CYCLES_PER_HALFWORD;
            return (
                Some(NativeReverbWrite::ClearWorkRange {
                    offset: u32::from(self.descriptor) * 512 + 277,
                    halfwords: 235,
                }),
                false,
            );
        }
        if self.descriptor == 96 {
            return (None, true);
        }
        self.descriptor += 1;
        self.phase = 0;
        let halfwords = if self.descriptor == 96 { 32 } else { 277 };
        self.remaining_cycles = halfwords * DMA_CYCLES_PER_HALFWORD;
        (
            Some(NativeReverbWrite::ClearWorkRange {
                offset: u32::from(self.descriptor) * 512,
                halfwords,
            }),
            false,
        )
    }
}

/// The driver's whole state is its snapshot: [`NativeSoundWork::snapshot`]
/// encodes every field, bound bank bodies included, and
/// [`NativeSoundWork::restore_snapshot`] decodes it on a cold driver of the
/// same qualified profile.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct NativeSoundDriver {
    profile: NativeSoundProfile,
    primary: SoundLane,
    /// One complete sound bus per armed recording lane.
    secondary: [Option<SoundLane>; RECORDING_LANES],
    iop_frame: u64,
    handle_counter: i32,
    wake_credits: u32,
    frame_waiting: bool,
    room_state: u8,
    room_flag: bool,
    requested_room: Option<RoomParameters>,
    active_room: RoomParameters,
    dirty: [u8; 2],
    dma: Option<DmaClear>,
    wet_mask: bool,
    last_command_serial: u64,
    deferred_plays: Vec<DeferredPlay>,
    /// The EE manager owns one ready-data source. Held service credits
    /// can receive its command before the next joined immutable preparation.
    deferred_bank_load: Option<DeferredBankLoad>,
    /// Map Attach's decoded member9 is prepared outside Run. Its physical bank8
    /// selection belongs to the credited ready-data completion, not to that
    /// immutable preparation.
    pending_map_bank: Option<NativeSoundBankAdmission>,
    reported_gap: Option<(String, String)>,
}

/// One credited span's next driver, its receipts and its PCM.
type Credited = (
    NativeSoundDriver,
    Vec<(u64, NativeSoundReceipt)>,
    NativeSoundPcm,
);

impl NativeSoundDriver {
    /// `lanes[i]` arms recording lane `i`'s own sound bus.
    pub fn new(profile: NativeSoundProfile, lanes: [bool; RECORDING_LANES]) -> io::Result<Self> {
        let effect = Arc::new(QualifiedReverbProfile::usa_libsd()?);
        let mut secondary: [Option<SoundLane>; RECORDING_LANES] = Default::default();
        for (lane, armed) in secondary.iter_mut().zip(lanes) {
            if armed {
                *lane = Some(SoundLane::new(effect.clone())?);
            }
        }
        Ok(Self {
            profile,
            primary: SoundLane::new(effect)?,
            secondary,
            iop_frame: 0,
            handle_counter: 15,
            wake_credits: 0,
            frame_waiting: false,
            room_state: 0,
            room_flag: false,
            requested_room: None,
            active_room: RoomParameters {
                mode: 5,
                depth: 0x3fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 100, 2500],
            },
            dirty: [50; 2],
            dma: None,
            wet_mask: true,
            last_command_serial: 0,
            deferred_plays: Vec::new(),
            deferred_bank_load: None,
            pending_map_bank: None,
            reported_gap: None,
        })
    }
    fn write(
        &mut self,
        credit: &BgmClockCredit,
        offset: u16,
        core: u8,
        write: NativeReverbWrite,
        writes: &mut Vec<StampedNativeReverbWrite>,
    ) -> io::Result<()> {
        let hardware = match write {
            NativeReverbWrite::SetEffectAttr {
                mode,
                depth,
                delay,
                feedback,
            } => EffectWrite::SetEffectAttr {
                mode,
                depth,
                delay,
                feedback,
            },
            NativeReverbWrite::OutputLevel(level) => EffectWrite::OutputLevel(level),
            NativeReverbWrite::Enable(value) => EffectWrite::Enable(value),
            NativeReverbWrite::ClearWorkArea { mode } => EffectWrite::ClearWorkArea { mode },
            NativeReverbWrite::ClearWorkRange { offset, halfwords } => {
                EffectWrite::ClearWorkRange { offset, halfwords }
            }
        };
        self.primary.cores[usize::from(core)].apply(hardware)?;
        for lane in self.secondary.iter_mut().flatten() {
            lane.cores[usize::from(core)].apply(hardware)?;
        }
        writes.push(StampedNativeReverbWrite {
            iop_frame: credit.iop_frame,
            service_serial: credit.serial,
            sample_offset: offset,
            core,
            write,
        });
        Ok(())
    }
    fn room_begin(
        &mut self,
        credit: &BgmClockCredit,
        offset: u16,
        room: RoomParameters,
        writes: &mut Vec<StampedNativeReverbWrite>,
    ) -> io::Result<()> {
        self.active_room = room;
        self.room_flag = true;
        self.room_state = 2;
        self.wet_mask = false;
        for core in 0..2 {
            self.write(
                credit,
                offset,
                core,
                NativeReverbWrite::Enable(false),
                writes,
            )?;
            self.write(
                credit,
                offset,
                core,
                NativeReverbWrite::SetEffectAttr {
                    mode: room.mode as u32,
                    depth: [0; 2],
                    delay: room.delay as u32,
                    feedback: room.feedback as u32,
                },
                writes,
            )?;
            self.write(
                credit,
                offset,
                core,
                NativeReverbWrite::Enable(true),
                writes,
            )?;
        }
        let (dma, first) = DmaClear::launch(0);
        self.dma = Some(dma);
        self.write(credit, offset, 0, first, writes)
    }
    fn run_wakes(
        &mut self,
        credit: &BgmClockCredit,
        offset: u16,
        writes: &mut Vec<StampedNativeReverbWrite>,
        receipts: &mut Vec<(u64, NativeSoundReceipt)>,
    ) -> io::Result<()> {
        while !self.frame_waiting && self.wake_credits != 0 {
            self.wake_credits -= 1;
            if self.room_state == 1 {
                if self.dma.is_some() {
                    self.wake_credits += 1;
                    return Ok(());
                }
                let room = self
                    .requested_room
                    .take()
                    .ok_or_else(|| invalid("room RPC state has no retained attributes"))?;
                self.room_begin(credit, offset, room, writes)?;
            } else if self.room_state == 2 && self.dma.is_none() {
                self.room_flag = false;
                self.room_state = 0;
            }
            self.drain_deferred_plays(receipts)?;
            // Csm6 runs before the first Csm7 semaphore wait even on the wake
            // which launches async clearing. Preserve that EVOL countdown.
            for core in 0..2 {
                if self.dirty[core] != 0 {
                    self.dirty[core] -= 1;
                    if self.dirty[core] == 0 {
                        let level = effect_output_levels([self.active_room.depth; 2], 64, 0);
                        self.write(
                            credit,
                            offset,
                            core as u8,
                            NativeReverbWrite::OutputLevel(level),
                            writes,
                        )?;
                    }
                }
            }
            self.primary.begin_frame();
            for lane in self.secondary.iter_mut().flatten() {
                lane.begin_frame();
            }
            self.frame_waiting = self.dma.is_some();
            if !self.frame_waiting {
                self.primary.publish_frame();
                for lane in self.secondary.iter_mut().flatten() {
                    lane.publish_frame();
                }
                self.wet_mask = true;
            }
        }
        Ok(())
    }
    fn dma_cycles(
        &mut self,
        mut cycles: u32,
        credit: &BgmClockCredit,
        offset: u16,
        writes: &mut Vec<StampedNativeReverbWrite>,
        receipts: &mut Vec<(u64, NativeSoundReceipt)>,
    ) -> io::Result<()> {
        while cycles != 0 {
            let Some(mut dma) = self.dma.take() else {
                break;
            };
            let take = cycles.min(dma.remaining_cycles);
            cycles -= take;
            dma.remaining_cycles -= take;
            if dma.remaining_cycles != 0 {
                self.dma = Some(dma);
                break;
            }
            let (write, finished) = dma.complete_phase();
            if let Some(write) = write {
                self.write(credit, offset, dma.core, write, writes)?;
            }
            if !finished {
                self.dma = Some(dma);
                continue;
            }
            if dma.core == 0 {
                let (next, first) = DmaClear::launch(1);
                self.dma = Some(next);
                self.write(credit, offset, 1, first, writes)?;
            } else {
                for core in 0..2 {
                    self.write(
                        credit,
                        offset,
                        core,
                        NativeReverbWrite::SetEffectAttr {
                            mode: self.active_room.mode as u32,
                            depth: [self.active_room.depth; 2],
                            delay: self.active_room.delay as u32,
                            feedback: self.active_room.feedback as u32,
                        },
                        writes,
                    )?;
                }
                self.frame_waiting = false;
                self.primary.publish_frame();
                for lane in self.secondary.iter_mut().flatten() {
                    lane.publish_frame();
                }
                self.wet_mask = true;
                self.run_wakes(credit, offset, writes, receipts)?;
            }
        }
        Ok(())
    }
    fn accept_play(&mut self, admin: u64, request: NativeSePlay) -> io::Result<NativeSoundReceipt> {
        if self.primary.absent_file(request) {
            // A sound-effect play returns -1 when the sound-data lookup fails,
            // before a handle is allocated or the sound driver sees an RPC, so
            // the page stays unvoiced. Retire the EE row with no handle and
            // consume no sound identity in any lane.
            return Ok(NativeSoundReceipt::Play {
                admin,
                handle: None,
            });
        }
        let handle = if self.handle_counter >= 0x00ff_ffff {
            0x10
        } else {
            self.handle_counter + 1
        };
        let accepted = self.primary.play(request, handle)?;
        for lane in self.secondary.iter_mut().flatten() {
            // The canonical IOP attempt consumes every lane's preparation even
            // when its allocator refuses the new sequence. No alternate
            // callback or independent request clock is introduced.
            lane.finish_preparation(request);
        }
        if accepted {
            self.handle_counter = handle;
            for lane in self.secondary.iter_mut().flatten() {
                let _ = lane.play(request, handle)?;
            }
        }
        Ok(NativeSoundReceipt::Play {
            admin,
            handle: Some(if accepted { handle } else { 0 }),
        })
    }
    fn drain_deferred_plays(
        &mut self,
        receipts: &mut Vec<(u64, NativeSoundReceipt)>,
    ) -> io::Result<()> {
        while let Some(play) = self.deferred_plays.first().copied() {
            if !self.bank_prepared(play.request) {
                break;
            }
            let receipt = self.accept_play(play.admin, play.request)?;
            self.deferred_plays.remove(0);
            // Command ingress is already committed. Its delayed callback keeps
            // the original producer serial without rewinding the ingress fence.
            receipts.push((play.serial, receipt));
        }
        Ok(())
    }
    fn complete_bank_load(&mut self, load: NativeBankLoad) -> io::Result<bool> {
        if load.slot == 8 {
            if let Some(admission) = self.pending_map_bank.as_ref() {
                if (
                    admission.slot,
                    admission.kind,
                    admission.alias,
                    admission.content_sha256,
                ) != (load.slot, load.kind, load.alias, load.content_sha256)
                {
                    return Err(invalid("credited map bank load source identity differs"));
                }
                self.primary.bind(admission, None, &self.deferred_plays)?;
                for (index, lane) in self.secondary.iter_mut().enumerate() {
                    if let Some(lane) = lane {
                        lane.bind(admission, Some(index), &self.deferred_plays)?;
                    }
                }
                self.pending_map_bank = None;
            }
        }
        // A historical body can still belong to keyed ADSR/ADPCM tails. Only
        // the current exact physical selection completes the ready-data load.
        Ok(self.primary.bindings.iter().any(|binding| {
            (
                binding.slot,
                binding.kind,
                binding.alias,
                binding.source_hash,
            ) == (load.slot, load.kind, load.alias, load.content_sha256)
                && binding.selected(&self.primary.banks)
        }))
    }
    fn bank_load_receipt(load: NativeBankLoad) -> NativeSoundReceipt {
        NativeSoundReceipt::LoadBank {
            request: load.request,
            slot: load.slot,
            kind: load.kind,
            alias: load.alias,
            content_sha256: load.content_sha256,
        }
    }
    fn drain_deferred_bank_load(
        &mut self,
        receipts: &mut Vec<(u64, NativeSoundReceipt)>,
    ) -> io::Result<()> {
        if let Some(load) = self.deferred_bank_load
            && self.complete_bank_load(load.request)?
        {
            self.deferred_bank_load = None;
            receipts.push((load.serial, Self::bank_load_receipt(load.request)));
        }
        Ok(())
    }
    fn command(
        &mut self,
        serial: u64,
        command: &NativeSoundCommand,
    ) -> io::Result<Option<NativeSoundReceipt>> {
        Ok(match command {
            NativeSoundCommand::LoadBank {
                request,
                slot,
                kind,
                alias,
                content_sha256,
            } => {
                let load = NativeBankLoad {
                    request: *request,
                    slot: *slot,
                    kind: *kind,
                    alias: *alias,
                    content_sha256: *content_sha256,
                };
                load.validate()?;
                if self.deferred_bank_load.is_some() {
                    return Err(invalid(
                        "native ReadyData task4 already owns a pending source",
                    ));
                }
                if self.complete_bank_load(load)? {
                    Some(Self::bank_load_receipt(load))
                } else {
                    self.deferred_bank_load = Some(DeferredBankLoad {
                        serial,
                        request: load,
                    });
                    None
                }
            }
            NativeSoundCommand::Play { admin, request } => {
                if !self.bank_prepared(*request) {
                    if !matches!(request.bank, 0..=9 | -3..=-1)
                        || self.deferred_plays.len() >= SE_ADMIN_ROWS
                        || self.deferred_plays.iter().any(|old| old.admin == *admin)
                    {
                        return Err(invalid(
                            "native bank-wait Play exceeds its retained administration domain",
                        ));
                    }
                    self.deferred_plays.push(DeferredPlay {
                        serial,
                        admin: *admin,
                        request: *request,
                    });
                    None
                } else {
                    Some(self.accept_play(*admin, *request)?)
                }
            }
            NativeSoundCommand::Stop { handle, fade } => {
                self.primary.stop(*handle, *fade)?;
                for lane in self.secondary.iter_mut().flatten() {
                    lane.stop(*handle, *fade)?;
                }
                None
            }
            NativeSoundCommand::Stack {
                handle,
                pushed,
                fade,
            } => {
                self.primary.stack(*handle, *pushed, *fade)?;
                for lane in self.secondary.iter_mut().flatten() {
                    lane.stack(*handle, *pushed, *fade)?;
                }
                None
            }
            NativeSoundCommand::Spatial(volume) => {
                self.primary.synth.update_native_spatial(*volume);
                for lane in self.secondary.iter_mut().flatten() {
                    lane.synth.update_native_spatial(*volume);
                }
                None
            }
            NativeSoundCommand::Query { request, rows } => {
                if rows.len() > 15 {
                    return Err(invalid("native SE RPC query exceeds fifteen rows"));
                }
                Some(NativeSoundReceipt::Query {
                    request: *request,
                    rows: rows
                        .iter()
                        .map(|(admin, handle)| (*admin, self.primary.live_slot(*handle).is_some()))
                        .collect(),
                })
            }
            NativeSoundCommand::SetReverb {
                request,
                parameters,
            } => {
                self.requested_room = Some(*parameters);
                self.room_state = 1;
                Some(NativeSoundReceipt::SetReverb {
                    request: *request,
                    accepted: true,
                })
            }
            NativeSoundCommand::QueryReverb { request } => Some(NativeSoundReceipt::QueryReverb {
                request: *request,
                ready: self.room_state != 0 || self.room_flag,
            }),
            NativeSoundCommand::Speaker { mode } => {
                self.primary.synth.set_native_speaker_mode(*mode);
                for lane in self.secondary.iter_mut().flatten() {
                    lane.synth.set_native_speaker_mode(*mode);
                }
                None
            }
        })
    }
    /// The held map ReadyData request names another source than `admission`.
    fn map_load_conflicts(&self, admission: &NativeSoundBankAdmission) -> bool {
        self.deferred_bank_load.is_some_and(|load| {
            load.request.slot == 8
                && (
                    load.request.kind,
                    load.request.alias,
                    load.request.content_sha256,
                ) != (admission.kind, admission.alias, admission.content_sha256)
        })
    }
    /// Every lane already selects this map bank and no other awaits its load.
    fn map_bank_selected(&self, admission: &NativeSoundBankAdmission) -> bool {
        self.pending_map_bank.is_none()
            && self.primary.selected_admission(admission, None)
            && self.secondary.iter().enumerate().all(|(index, lane)| {
                lane.as_ref()
                    .is_none_or(|lane| lane.selected_admission(admission, Some(index)))
            })
    }
    /// One credited span. With `block`, each lane mixes the samples left
    /// after the effect DMA in one pass; without it every sample renders on
    /// its own, as it must while a DMA is in flight.
    fn advance_with(
        &self,
        credit: &BgmClockCredit,
        commands: &[(u64, NativeSoundCommand)],
        block: bool,
    ) -> io::Result<Credited> {
        self.validate()?;
        if self.iop_frame.checked_add(1) != Some(credit.iop_frame)
            || credit.dma_frames != 800
            || commands.len() > 128
        {
            return Err(invalid(
                "native sound credit skipped its exact IOP predecessor",
            ));
        }
        let mut next = self.clone();
        let mut receipts = Vec::new();
        // The ready-data source completion is independent of the driver's frame
        // semaphore. Admission alone emits no receipt; the next real credit
        // delivers this RPC identity before ready deferred Plays.
        next.drain_deferred_bank_load(&mut receipts)?;
        if !next.frame_waiting {
            // This accepted credit is the next driver wake after preparation.
            // Earlier ready RPCs precede new commands arriving at that cut.
            next.drain_deferred_plays(&mut receipts)?;
        }
        for (serial, command) in commands {
            if *serial <= next.last_command_serial {
                return Err(invalid(
                    "native sound command incarnation was replayed twice",
                ));
            }
            if let Some(receipt) = next.command(*serial, command)? {
                receipts.push((*serial, receipt));
            }
            next.last_command_serial = *serial;
        }
        next.iop_frame = credit.iop_frame;
        next.wake_credits = next
            .wake_credits
            .checked_add(1)
            .ok_or_else(|| invalid("native frame wake debt overflow"))?;
        let mut writes = Vec::new();
        next.run_wakes(credit, 0, &mut writes, &mut receipts)?;
        // Every Play a mark answered has retired at this credit's wakes. A
        // later Play of the same alias asks its preparation again.
        next.primary.retain_absent(&next.deferred_plays);
        let mut pcm = Vec::with_capacity(800);
        let mut shares = ListenerShares {
            speech: Vec::with_capacity(800),
            felt: Vec::with_capacity(800),
        };
        let mut alternate: [Option<Vec<[i16; 2]>>; RECORDING_LANES] = std::array::from_fn(|lane| {
            next.secondary[lane]
                .as_ref()
                .map(|_| Vec::with_capacity(800))
        });
        for sample in 0..800 {
            if block && next.dma.is_none() {
                // Without a DMA in flight no wake, register write or wet-mask
                // change can happen for the rest of this credit, and the lanes
                // share no state.
                let frames = usize::from(800 - sample);
                next.primary
                    .render_block(next.wet_mask, frames, &mut pcm, Some(&mut shares))?;
                for (lane, output) in next.secondary.iter_mut().zip(&mut alternate) {
                    if let (Some(lane), Some(output)) = (lane, output) {
                        lane.render_block(next.wet_mask, frames, output, None)?;
                    }
                }
                break;
            }
            let (frame, [spoken, felt]) = next.primary.render_sample(next.wet_mask)?;
            pcm.push(frame);
            shares.speech.push(spoken);
            shares.felt.push(felt);
            for (lane, output) in next.secondary.iter_mut().zip(&mut alternate) {
                if let (Some(lane), Some(output)) = (lane, output) {
                    output.push(lane.render_sample(next.wet_mask)?.0);
                }
            }
            next.dma_cycles(
                IOP_CYCLES_PER_SAMPLE,
                credit,
                sample + 1,
                &mut writes,
                &mut receipts,
            )?;
        }
        if let Some((finding, detail)) = next.primary.synth.accuracy_gap() {
            let gap = (
                finding.to_owned(),
                detail.chars().take(512).collect::<String>(),
            );
            if next.reported_gap.as_ref() != Some(&gap) {
                if next.last_command_serial == 0 {
                    return Err(invalid(
                        "native sound gap has no originating source command",
                    ));
                }
                receipts.push((
                    next.last_command_serial,
                    NativeSoundReceipt::Unsupported {
                        finding: gap.0.clone(),
                        detail: gap.1.clone(),
                    },
                ));
                next.reported_gap = Some(gap);
            }
        }
        let [sounding_se, sounding_voice] = next.primary.sounding();
        let output = NativeSoundPcm {
            ee_tick: credit.ee_tick,
            iop_frame: credit.iop_frame,
            service_serial: credit.serial,
            pcm: pcm.into(),
            alternate_pcm: alternate.map(|pcm| pcm.map(Into::into)),
            speech_pcm: silent_or(shares.speech),
            felt_pcm: silent_or(shares.felt),
            sounding_se,
            sounding_voice,
            writes: writes.into(),
        };
        output.validate()?;
        next.validate()?;
        Ok((next, receipts, output))
    }
}

impl NativeSoundWork for NativeSoundDriver {
    fn profile(&self) -> &NativeSoundProfile {
        &self.profile
    }
    fn iop_frame(&self) -> u64 {
        self.iop_frame
    }
    fn bank_prepared(&self, request: NativeSePlay) -> bool {
        (request.bank != 8 || self.pending_map_bank.is_none())
            && self
                .deferred_bank_load
                .is_none_or(|load| load.request.slot != request.bank)
            && self.primary.prepared(request)
    }
    fn pending_bank_demands(&self) -> Vec<NativeSePlay> {
        self.deferred_plays
            .iter()
            .filter(|play| !self.bank_prepared(play.request))
            .map(|play| play.request)
            .collect()
    }
    fn pending_bank_load_demands(&self) -> Vec<NativeBankLoad> {
        self.deferred_bank_load
            .iter()
            .map(|load| load.request)
            .collect()
    }
    fn bind_bank(
        &self,
        admission: &NativeSoundBankAdmission,
    ) -> io::Result<Arc<dyn NativeSoundWork>> {
        admission.validate()?;
        let mut next = self.clone();
        if admission.slot == 8 {
            if next.map_load_conflicts(admission) {
                return Err(invalid(
                    "map ReadyData admission differs from its pending request",
                ));
            }
            // A held credit can complete the ready-data load after the host snapshots
            // its preparation demands. Re-admitting that completed selection
            // must not create another pending load with no RPC to retire it.
            if next.map_bank_selected(admission) {
                next.validate()?;
                return Ok(Arc::new(next));
            }
            // The map's sound row owns one ready-data source at a time.
            // Keep the current bank and all keyed tails until the actual
            // joined source credit selects this replacement.
            if next.pending_map_bank.as_ref().is_some_and(|pending| {
                (pending.kind, pending.alias, pending.content_sha256)
                    != (admission.kind, admission.alias, admission.content_sha256)
            }) {
                return Err(invalid(
                    "map bank preparation replaced an unfinished ReadyData source",
                ));
            }
            next.pending_map_bank = Some(admission.clone());
        } else if admission.is_absent() {
            // No body to upload: only the primary lane decides whether a Play
            // reaches Csd, so the mark is held there alone.
            next.primary.mark_absent(admission.slot, admission.alias)?;
        } else {
            next.primary.bind(admission, None, &next.deferred_plays)?;
            for (index, lane) in next.secondary.iter_mut().enumerate() {
                if let Some(lane) = lane {
                    lane.bind(admission, Some(index), &next.deferred_plays)?;
                }
            }
        }
        next.validate()?;
        Ok(Arc::new(next))
    }
    fn binds_unchanged(&self, admission: &NativeSoundBankAdmission) -> bool {
        if admission.slot == 8 {
            !self.map_load_conflicts(admission) && self.map_bank_selected(admission)
        } else if admission.is_absent() {
            let source = (admission.slot, admission.alias);
            self.primary.absent_files.contains(&source)
        } else {
            let plays = &self.deferred_plays;
            self.primary.binds_unchanged(admission, None, plays)
                && self.secondary.iter().enumerate().all(|(index, lane)| {
                    // The array position, not the count of armed lanes, picks
                    // the lane's alternate.
                    lane.as_ref()
                        .is_none_or(|lane| lane.binds_unchanged(admission, Some(index), plays))
                })
        }
    }
    fn recover_bank_preparation(
        &self,
        admission: &NativeSoundBankAdmission,
    ) -> io::Result<Option<NativeSoundBankRecovery>> {
        // This fallback owns only the immutable preparation cache. Malformed
        // bytes, source identities, and actual ready-data RPCs are not ignored.
        admission.validate()?;
        self.validate()?;
        if admission.slot < 0 && !admission.is_absent() {
            // A file source that cannot be held (slot or byte budget) leaves
            // its queued Play waiting forever. Answer it as the absent source
            // sound-data lookup reports: that Play retires with
            // no handle. The caller publishes the original error as SC17.
            let mut next = self.clone();
            next.primary.mark_absent(admission.slot, admission.alias)?;
            next.validate()?;
            return Ok(Some(NativeSoundBankRecovery {
                next: Arc::new(next),
                action: "drop the unbindable file source; its queued Play retires silently",
            }));
        }
        if admission.slot != 8 {
            return Ok(None);
        }
        let identity = (admission.kind, admission.alias, admission.content_sha256);
        if self.deferred_bank_load.is_some_and(|load| {
            load.request.slot == 8
                && (
                    load.request.kind,
                    load.request.alias,
                    load.request.content_sha256,
                ) != identity
        }) {
            return Ok(Some(NativeSoundBankRecovery {
                next: Arc::new(self.clone()),
                action: "discard stale map bank preparation; preserve the in-flight ReadyData source for the next joined preparation",
            }));
        }
        if self.pending_map_bank.as_ref().is_some_and(|pending| {
            (pending.kind, pending.alias, pending.content_sha256) != identity
        }) {
            let mut next = self.clone();
            next.pending_map_bank = None;
            return Ok(Some(NativeSoundBankRecovery {
                next: next.bind_bank(admission)?,
                action: "replace stale unselected map preparation; preserve live voices and complete the requested ReadyData on its source credit",
            }));
        }
        Ok(None)
    }
    fn advance(
        &self,
        credit: &BgmClockCredit,
        commands: &[(u64, NativeSoundCommand)],
    ) -> io::Result<NativeSoundStep> {
        let (next, receipts, output) = self.advance_with(credit, commands, true)?;
        Ok(NativeSoundStep {
            next: Arc::new(next),
            receipts,
            output,
        })
    }
    fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0x534e_4457);
        self.profile.fold_digest(word);
        crate::voice::fold_u64(word, self.iop_frame);
        word(self.handle_counter as u32);
        word(self.wake_credits);
        word(u32::from(self.frame_waiting));
        word(u32::from(self.room_state));
        word(u32::from(self.room_flag));
        word(u32::from(self.requested_room.is_some()));
        if let Some(room) = self.requested_room {
            fold_room(room, word);
        }
        fold_room(self.active_room, word);
        for dirty in self.dirty {
            word(u32::from(dirty));
        }
        word(u32::from(self.dma.is_some()));
        if let Some(dma) = self.dma {
            word(u32::from(dma.core));
            word(u32::from(dma.descriptor));
            word(u32::from(dma.phase));
            word(dma.remaining_cycles);
        }
        word(u32::from(self.wet_mask));
        crate::voice::fold_u64(word, self.last_command_serial);
        word(self.deferred_plays.len() as u32);
        for play in &self.deferred_plays {
            crate::voice::fold_u64(word, play.serial);
            NativeSoundCommand::Play {
                admin: play.admin,
                request: play.request,
            }
            .fold_digest(word);
        }
        word(u32::from(self.deferred_bank_load.is_some()));
        if let Some(load) = self.deferred_bank_load {
            crate::voice::fold_u64(word, load.serial);
            NativeSoundCommand::LoadBank {
                request: load.request.request,
                slot: load.request.slot,
                kind: load.request.kind,
                alias: load.request.alias,
                content_sha256: load.request.content_sha256,
            }
            .fold_digest(word);
        }
        word(u32::from(self.reported_gap.is_some()));
        word(u32::from(self.pending_map_bank.is_some()));
        if let Some(bank) = &self.pending_map_bank {
            word(bank.slot as u32);
            word(u32::from(bank.kind));
            word(bank.alias);
            for hash in [
                Some(bank.content_sha256),
                bank.vocal.as_ref().map(|value| value.content_sha256),
                bank.alternates[0]
                    .as_ref()
                    .map(|value| value.content_sha256),
            ] {
                word(u32::from(hash.is_some()));
                if let Some(hash) = hash {
                    for part in hash.as_chunks::<4>().0 {
                        word(u32::from_le_bytes(*part));
                    }
                }
            }
            // Later lanes fold only when they carry a substitution.
            for (lane, alternate) in bank.alternates.iter().enumerate().skip(1) {
                if let Some(alternate) = alternate {
                    word(lane as u32);
                    for part in alternate.content_sha256.as_chunks::<4>().0 {
                        word(u32::from_le_bytes(*part));
                    }
                }
            }
            for vocal in bank.vocal.iter().chain(bank.alternates.iter().flatten()) {
                word(vocal.programs.len() as u32);
                for program in vocal.programs.iter() {
                    word(u32::from(*program));
                }
            }
        }
        if let Some((finding, detail)) = &self.reported_gap {
            for value in [finding, detail] {
                for part in lycoris_formats::sac::work::hash(value.as_bytes())
                    .as_chunks::<4>()
                    .0
                {
                    word(u32::from_le_bytes(*part));
                }
            }
        }
        self.primary.fold_future(word);
        // One bit per armed lane, then each lane in order.
        word(
            self.secondary
                .iter()
                .enumerate()
                .filter(|(_, lane)| lane.is_some())
                .fold(0u32, |mask, (lane, _)| mask | (1 << lane)),
        );
        for lane in self.secondary.iter().flatten() {
            lane.fold_future(word);
        }
    }
    fn retained_bytes(&self) -> usize {
        // A bank body a recording lane shares with the main lane or an
        // earlier lane is one allocation and counts once.
        let mut lanes = 0;
        for (index, lane) in self.secondary.iter().enumerate() {
            let Some(lane) = lane else {
                continue;
            };
            let earlier = &self.secondary[..index];
            lanes += lane.retained_bytes_beside_bodies()
                + lane
                    .banks
                    .bodies()
                    .filter(|body| {
                        !self.primary.holds_body(body)
                            && !earlier.iter().flatten().any(|other| other.holds_body(body))
                    })
                    .map(|body| body.len())
                    .sum::<usize>();
        }
        mem::size_of::<Self>()
            + self.primary.retained_bytes()
            + lanes
            + self.deferred_plays.capacity() * mem::size_of::<DeferredPlay>()
            + self.pending_map_bank.as_ref().map_or(0, |bank| {
                let vocals = || bank.vocal.iter().chain(bank.alternates.iter().flatten());
                bank.bytes.len()
                    + vocals()
                        .enumerate()
                        .map(|(index, voice)| {
                            let shared = Arc::ptr_eq(&voice.bytes, &bank.bytes)
                                || vocals()
                                    .take(index)
                                    .any(|earlier| Arc::ptr_eq(&earlier.bytes, &voice.bytes));
                            let bytes = if shared { 0 } else { voice.bytes.len() };
                            bytes + mem::size_of_val(voice.programs.as_ref())
                        })
                        .sum::<usize>()
            })
    }
    fn validate(&self) -> io::Result<()> {
        if let Some(load) = self.deferred_bank_load {
            load.request.validate()?;
            if load.serial == 0 || load.serial > self.last_command_serial {
                return Err(invalid("pending ReadyData command identity is invalid"));
            }
        }
        self.primary.validate_bindings()?;
        for lane in self.secondary.iter().flatten() {
            lane.validate_bindings()?;
        }
        if let Some(bank) = &self.pending_map_bank {
            if bank.slot != 8
                || bank.kind > 5
                || bank.bytes.is_empty()
                || bank.bytes.len() > lycoris_engine::native_sound::SOUND_BANK_LIMIT
            {
                return Err(invalid(
                    "pending map ReadyData body exceeds its source domain",
                ));
            }
        }
        if !(15..=0x00ff_ffff).contains(&self.handle_counter)
            || self.wake_credits > 4096
            || self.room_state > 2
            || self.primary.handles.len() > 48
            || self.primary.pending_events.len() > 4096
            || self.deferred_plays.len() > SE_ADMIN_ROWS
            || self.deferred_plays.iter().enumerate().any(|(index, play)| {
                play.serial == 0
                    || play.serial > self.last_command_serial
                    || !matches!(play.request.bank, 0..=9 | -3..=-1)
                    || self.deferred_plays[..index]
                        .iter()
                        .any(|old| old.admin == play.admin || old.serial >= play.serial)
            })
            || self.retained_bytes() > SOUND_WORK_LIMIT
            || self.dma.is_some_and(|dma| {
                dma.core > 1
                    || dma.descriptor > 96
                    || dma.phase > 1
                    || dma.remaining_cycles == 0
                    || dma.remaining_cycles > 277 * DMA_CYCLES_PER_HALFWORD
            })
        {
            return Err(invalid(
                "native sound driver exceeds its retained source domain",
            ));
        }
        Ok(())
    }
    fn snapshot(&self) -> io::Result<Vec<u8>> {
        lycoris_core::snapshot::encode(self)
    }
    /// Rebuild a saved driver. The cold driver only qualifies it: a driver
    /// saved under another sound profile is refused, and every bound bank
    /// body comes from the snapshot itself.
    fn restore_snapshot(&self, bytes: &[u8]) -> io::Result<Arc<dyn NativeSoundWork>> {
        let saved: Self = lycoris_core::snapshot::decode(bytes, None)?;
        if saved.profile != self.profile {
            return Err(invalid(
                "saved native sound driver belongs to another qualified sound profile",
            ));
        }
        saved.primary.validate_restored()?;
        for lane in saved.secondary.iter().flatten() {
            lane.validate_restored()?;
        }
        saved.validate()?;
        Ok(Arc::new(saved))
    }
}

fn fold_room(room: RoomParameters, word: &mut dyn FnMut(u32)) {
    for value in [room.mode, room.depth, room.delay, room.feedback]
        .into_iter()
        .chain(room.distance_curve)
    {
        word(value as u32);
    }
}
fn fold_event(event: VoiceEvent, word: &mut dyn FnMut(u32)) {
    match event {
        VoiceEvent::KeyOn {
            voice,
            sequence,
            track,
            note,
            velocity,
            program,
            zone_offset,
            key,
        } => {
            word(0);
            for value in [voice, sequence, track, zone_offset] {
                crate::voice::fold_usize(word, value);
            }
            word(u32::from(note));
            word(u32::from(velocity));
            word(u32::from(program));
            key.fold_future(word);
        }
        VoiceEvent::KeyOff { voice } => {
            word(1);
            crate::voice::fold_usize(word, voice);
        }
        VoiceEvent::Stolen { voice } => {
            word(2);
            crate::voice::fold_usize(word, voice);
        }
        VoiceEvent::Retune { voice, pitch } => {
            word(3);
            crate::voice::fold_usize(word, voice);
            word(u32::from(pitch));
        }
        VoiceEvent::Relevel { voice, voll, volr } => {
            word(4);
            crate::voice::fold_usize(word, voice);
            word(voll as u32);
            word(volr as u32);
        }
        VoiceEvent::Dropped {
            sequence,
            track,
            note,
            reason,
        } => {
            word(5);
            crate::voice::fold_usize(word, sequence);
            crate::voice::fold_usize(word, track);
            word(u32::from(note));
            word(reason as u32);
        }
        VoiceEvent::SequenceEnd { sequence } => {
            word(6);
            crate::voice::fold_usize(word, sequence);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/native_sound/tests.rs"]
mod tests;
