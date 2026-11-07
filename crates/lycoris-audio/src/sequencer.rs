use crate::bank::SeBankSet;
use crate::voice::{PITCH_MAX, VoiceKeyOn};
use lycoris_formats::seqw::{AdsrOverride, Command, CommandKind, Sequencer, Zone};
use std::{io, mem::size_of};

mod lfo;
use lfo::{CsmRandom, LfoState};

/// `Csm_ .rodata 0x59CC`: 108 halfwords, one per folded note index. The SPU2
/// plays the sample at `48000 * TABLE[n] / 0x1000` Hz.
pub const PITCH_TABLE: [u16; 108] = [
    0x0085, 0x008d, 0x0096, 0x009f, 0x00a8, 0x00b2, 0x00bd, 0x00c8, 0x00d4, 0x00e1, 0x00ee, 0x00fc,
    0x010b, 0x011b, 0x012c, 0x013e, 0x0151, 0x0165, 0x017a, 0x0191, 0x01a9, 0x01c2, 0x01dd, 0x01f9,
    0x0217, 0x0237, 0x0259, 0x027d, 0x02a2, 0x02cb, 0x02f5, 0x0322, 0x0352, 0x0384, 0x03ba, 0x03f3,
    0x042f, 0x046f, 0x04b2, 0x04fa, 0x0545, 0x0596, 0x05eb, 0x0645, 0x06a4, 0x0709, 0x0775, 0x07e6,
    0x085f, 0x08de, 0x0965, 0x09f4, 0x0a8b, 0x0b2c, 0x0bd6, 0x0c8a, 0x0d49, 0x0e13, 0x0eea, 0x0fcd,
    0x10be, 0x11bc, 0x12ca, 0x13e8, 0x1517, 0x1658, 0x17ad, 0x1915, 0x1a93, 0x1c27, 0x1dd4, 0x1f9a,
    0x217c, 0x2378, 0x2594, 0x27d0, 0x2a2e, 0x2cb0, 0x2f5a, 0x322a, 0x3526, 0x384e, 0x3ba8, 0x3f34,
    0x42f8, 0x46f0, 0x4b28, 0x4fa0, 0x545c, 0x5960, 0x5eb4, 0x6454, 0x6a4c, 0x709c, 0x7750, 0x7e68,
    0x85f0, 0x8de0, 0x9650, 0x9f40, 0xa8b8, 0xb2c0, 0xbd68, 0xc8a8, 0xd498, 0xe138, 0xeea0, 0xfcd0,
];

/// `Csd_` accumulates this many units per tick.
pub const TICK_UNIT: u32 = 0x1_0000;
/// The tempo the increment is expressed against (`Csd_ 0x004CE8`).
pub const TEMPO_REFERENCE: u32 = 75;
/// Slot `+0x10`, the retime controller's value at init (`Csd_ 0x004D04`).
pub const DEFAULT_RETIME: u8 = 64;
/// `Csm_` track records, `.bss 0x6D40` stride `0x3C` to the end of `.bss`.
pub const TRACK_RECORDS: usize = 128;
/// `Csd_` sequence slots, `0x0101B0` stride `0x90`.
pub const SEQUENCE_SLOTS: usize = 48;
/// SPU2 voices, 24 per core.
pub const VOICE_COUNT: usize = 48;
/// `Csd_`'s note-off table.
pub const NOTE_OFF_ENTRIES: usize = 64;
/// `Csd_ 0x000C40`: a fifth `0x7C` is ignored.
pub const LOOP_DEPTH: usize = 4;
/// Commands one track may run inside one tick before the run is cut short.
/// The module has no such limit; a zero-delay `0x7C`/`0x7D 0` pair would spin
/// for ever, so this port bounds it and says so.
pub const COMMANDS_PER_TICK: usize = 4096;

/// `Csd_`'s per-slot ramp records, `slot+0x20 + 16*i` for `i` in `0..7`
/// (`Csd_ 0x00039C`-`0x000478`, the memset of 112 bytes at `0x004D28`).
pub const SLOT_RAMPS: usize = 7;

pub const VOLUME_RAMP: usize = 6;
/// The value the volume ramp settles at (`Csd_ 0x004D5C` writes `0x7F` as the
/// play-path target).
pub const VOLUME_RAMP_FULL: i16 = 0x7f;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// MIPS `sra` after the module's `bgez`/`addiu` bias: division that truncates
/// toward zero. The LFO's un-biased arithmetic shifts remain in its owner.
fn shift_toward_zero(value: i32, bits: u32) -> i32 {
    if value < 0 {
        (value + ((1 << bits) - 1)) >> bits
    } else {
        value >> bits
    }
}

pub fn tick_increment(tempo: u8, retime: u8) -> u32 {
    let numerator = u64::from(tempo) * (u64::from(retime) << 10);
    let product = numerator * 0x1B4E_81B5;
    ((product >> 35) & 0xffff_ffff) as u32
}

/// Ticks per second a tempo runs at, given the engine's frame rate.
pub fn ticks_per_frame_units(tempo: u8, retime: u8) -> u32 {
    tick_increment(tempo, retime)
}

/// `Csm_ sub_000E64` `0x000FC4`-`0x000FF0`: fold by octaves into `0 < n < 84`.
fn fold_note(mut note: i32) -> i32 {
    while note <= 0 {
        note += 12;
    }
    while note >= 84 {
        note -= 12;
    }
    note
}

/// `Csm_ sub_000E64` `0x00100C`-`0x001078`.
///
/// `note` is the already-summed integer index and `fine` the signed
/// sixty-fourths accumulator `a2`; the sign of `a2` picks which neighbour the
/// interpolation walks toward, and its magnitude's low six bits are the phase.
pub fn pitch_from_table(note: i32, fine: i32) -> u16 {
    let index = fold_note(note) as usize;
    let base = i32::from(PITCH_TABLE[index.min(PITCH_TABLE.len() - 1)]);
    let value = if fine >= 0 {
        let phase = fine & 0x3f;
        let next = i32::from(PITCH_TABLE[(index + 1).min(PITCH_TABLE.len() - 1)]);
        base + ((((next - base) << 10) * phase) >> 16)
    } else {
        let phase = (-fine) & 0x3f;
        let previous = i32::from(PITCH_TABLE[index.saturating_sub(1)]);
        base - ((((base - previous) << 10) * phase) >> 16)
    };
    value.clamp(0, i32::from(PITCH_MAX)) as u16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeParams {
    /// Unused by `Csm_`'s track record; carried so a report can show it.
    pub p5: i32,
    /// Track `+0x27`, a level factor.
    pub p6: u8,
    /// Track `+0x2C`, a pan offset around `0x40`.
    pub p7: u8,
    /// Track `+0x1A`, a pitch offset in units of `12/128` semitone.
    pub p8: i16,
}

/// One `PlaySe(bank, id, packed, object, p5..p8)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaySe {
    /// Signed 5-bit slot: 0 keep-SE, 8 the map bank, 9 an event-SE bank,
    /// -2/-3 name file-SE aliases (sound kinds1/2); -1 is the page voice lane.
    pub bank: i32,
    pub id: u32,

    pub packed: u32,
    /// Whether Command75 selected a character (mode 1) or background (mode 2) node.
    /// Resolved sources carry native stereo gains; unresolved sources retain
    /// the explicit positional diagnostic.
    pub positional: bool,
    pub spatial: Option<lycoris_engine::world::audio::SpatialVolume>,
    pub params: SeParams,
}

/// Why a note produced no voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DropReason {
    /// The track's mute flag (controller `0x08`) was set.
    Muted,
    /// No loaded bank declares the program.
    ProgramNotResident,
    /// The program is resident but no zone's note/velocity/status matched.
    NoZone,
    /// The zone's sample offset is outside its bank's ADPCM area.
    NoBody,
    /// Every voice was busy and none had a worse priority (`Csm_ 0x003988`).
    NoVoice,
}

/// What the interpreter asks the mixer to do, in module order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VoiceEvent {
    /// Key on SPU2 voice `voice` with a fully resolved register set.
    KeyOn {
        voice: usize,
        sequence: usize,
        track: usize,
        note: u8,
        velocity: u8,
        /// The 14-bit program the note resolved through, so a report can name
        /// what `Csm_ sub_002E30` actually found.
        program: u16,
        /// Byte offset of the chosen zone inside its bank's container.
        zone_offset: usize,
        key: VoiceKeyOn,
    },
    /// Key off: the envelope enters release.
    KeyOff { voice: usize },
    /// The voice was taken for a more important note and must stop at once.
    Stolen { voice: usize },
    /// A dirty pitch bit rewrote a live voice (`Csm_ sub_00048C`).
    Retune { voice: usize, pitch: u16 },
    /// A dirty level bit rewrote a live voice.
    Relevel { voice: usize, voll: i16, volr: i16 },
    /// A note that allocated nothing.
    Dropped {
        sequence: usize,
        track: usize,
        note: u8,
        reason: DropReason,
    },
    /// Every track of a sequence has ended and it holds no voice.
    SequenceEnd { sequence: usize },
}

/// A behaviour the module has and this port does not.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Diagnostic {
    #[serde_as(as = "lycoris_core::snapshot::StaticStr")]
    pub code: lycoris_core::snapshot::StaticName,
    pub detail: String,
}

/// Sequence track playback state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TrackRecord {
    /// `+0x00`: bit 3 mute, bit 4 keyboard pan, bit 5 portamento.
    pub flags: u16,
    pub spatial: Option<lycoris_engine::world::audio::SpatialVolume>,
    /// `+0x08`: `C0`'s low 14 bits, controller `0x20`'s bits 14..18.
    pub program: u32,
    /// `+0x10..+0x17`.
    pub adsr: AdsrOverride,
    pub bend: i16,
    pub p8: i16,
    pub bend_range: u8,
    pub p8_range: u8,
    pub detune: i8,
    /// `+0x1F`, summed into the fine accumulator beside the detune.
    pub fine_offset: i8,
    /// Controllers01..04: native track +20/+22/+23/+24.
    pub lfo_delay: u16,
    pub lfo_depth: u8,
    pub lfo_speed: u8,
    pub lfo_fade: u8,
    /// Controllers0D/17: native track +31/+32.
    pub random_fine: u8,
    pub random_velocity: u8,
    pub volume: u8,
    pub expression: u8,
    pub p6: u8,
    /// `+0x28`, controller `0x10` (`Csm_ 0x002240`). No sequence record in
    /// either corpus sends it; `Csd_`'s ramp 2 does, seeded `0x7F`
    /// (`Csd_ 0x004D48`).
    pub level_a: u8,
    /// `+0x29`, controller `0x12` (`Csm_ 0x0022AC`). This is the **sequence
    /// volume**: `Csd_`'s ramp 6 broadcasts it to every track of a slot once a
    /// frame, and a `StopSe` fade is exactly that ramp walking to zero. It
    /// enters the level at [`Synth::volumes`]' third stage.
    pub level_b: u8,
    pub pressure: u8,
    pub pan: u8,
    pub p7: u8,
    pub transpose1: i8,
    pub transpose2: i8,
    pub reverb_lock: u8,
    pub reverb_send: u8,
    pub portamento_time: u8,
    pub last_note: u8,
    /// The sequence record's `+0x08`, which is what voice stealing compares.
    pub priority: u8,
    /// Which loaded bank the sequence came from.
    pub bank: usize,
    /// `+0x02`: bit 0 pitch, bit 1 level, bit 2 ADSR, bit 3 override.
    pub dirty: u8,
    used: bool,
}

impl Default for TrackRecord {
    /// `Csm::14` `0x004428`'s initial values.
    fn default() -> Self {
        Self {
            flags: 0,
            spatial: None,
            program: 0,
            adsr: AdsrOverride::default(),
            bend: 0,
            p8: 0,
            bend_range: 12,
            p8_range: 12,
            detune: 0,
            fine_offset: 0,
            lfo_delay: 0,
            lfo_depth: 0,
            lfo_speed: 0x20,
            lfo_fade: 0,
            random_fine: 0,
            random_velocity: 0,
            volume: 0x7f,
            expression: 0x7f,
            p6: 0x7f,
            level_a: 0x7f,
            level_b: 0x7f,
            pressure: 0,
            pan: 0x40,
            p7: 0x40,
            transpose1: 0,
            transpose2: 0,
            reverb_lock: 0,
            reverb_send: 0,
            portamento_time: 4,
            last_note: 0x3c,
            priority: 0x20,
            bank: 0,
            dirty: 0,
            used: false,
        }
    }
}

impl TrackRecord {
    pub fn muted(&self) -> bool {
        self.flags & 0x08 != 0
    }
    pub fn keyboard_pan(&self) -> bool {
        self.flags & 0x10 != 0
    }
}

/// `Csm_` voice record, `0x5CC0 + 0x48 * voice`; the fields the pitch, level and
/// pan routines read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct VoiceRecord {
    active: bool,
    sequence: usize,
    track: usize,
    /// `+0x02`.
    note: u8,
    /// `+0x03`.
    velocity: u8,
    /// `+0x13`/`+0x14`, advanced once per Csm frame and seeded at note-on.
    portamento_counter: u8,
    start_note: u8,
    /// Articulation `+0x08`, used when the zone has flag 0x40.
    zone_portamento_time: u8,
    /// `+0x23`, the zone's fine tune.
    zone_fine: i8,
    /// `+0x22`, the zone's coarse tune.
    zone_coarse: i8,
    /// `+0x0A`, the zone's flag byte; bits 0..1 are the velocity curve.
    zone_flags: u8,
    /// `+0x20`/`+0x21`.
    volume_left: u8,
    volume_right: u8,
    /// `+0x24`, seeded from the articulation level.
    art_level: u8,
    /// `+0x25`, the articulation pan.
    art_pan: u8,
    /// `+0x16`, the wet-route byte.
    wet: u8,
    /// `+0x17`, the reverb split's level factor.
    level_factor: u8,
    /// `+0x09`, the signed random fine byte stored at31F8/321C.
    random_fine: i8,
    lfo: LfoState,
    /// `+0x26`, the modulation output. No articulation in either corpus carries
    /// a modulation list, so it stays zero.
    modulation: i16,
}

/// Everything one note-on already knows before a zone picks its voice, grouped
/// so the allocation path stays one argument wide.
#[derive(Debug, Clone, Copy)]
struct StartVoice {
    slot: usize,
    track: usize,
    record: usize,
    bank_index: usize,
    program: u16,
    note: u8,
    velocity: u8,
}

/// What one [`LevelRamp::step`] did, which is `Csd_ sub_04AC`'s return value.
pub use lycoris_engine::native_audio_ramp::{LevelRamp, RampState};

/// One `0x7C` frame: where to jump back to and how many passes are left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct LoopFrame {
    pc: usize,
    /// `Csd_ 0x000C94` stores `0xFF` as "not yet initialised".
    counter: u8,
}

/// One track's cursor over its already-decoded command list.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct TrackCursor {
    commands: Vec<Command>,
    record: usize,
    pc: usize,
    wait: u32,
    stack: [LoopFrame; LOOP_DEPTH],
    depth: usize,
    counter: u16,
    /// Csd track +21/+22: probability and signed cumulative gate drift.
    gate_probability: u8,
    gate_drift: i8,
    ended: bool,
}

/// One scheduled note-off, `Csd_`'s 64-entry table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PendingNoteOff {
    track: usize,
    note: u8,
    remaining: u32,
}

/// One `Csd_` sequence slot.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SequenceSlot {
    id: usize,
    /// Record `+0x06`, the same-type polyphony key and the EE status report.
    kind: u16,
    /// Record `+0x08`.
    priority: u8,
    bank: usize,

    bank_slot: i32,

    key: u32,
    tempo: u8,
    retime: u8,
    increment: u32,
    accumulator: u32,
    /// Ramp 6, `slot+0x80`: `Csm_` controller `0x12` into every track's
    /// `+0x29`. A `StopSe` fade walks it to zero.
    volume: LevelRamp,
    /// Csd ramp0 -> Csm controller0E/p6. Zero mutes without tearing down.
    field_volume: LevelRamp,

    restore_volume: u8,
    pushed: bool,
    /// `[slot+0x00]`'s bit 31: the slot is stopping and the **next** frame's
    /// walk tears it down (`Csd_ 0x0000FC`-`0x000120`).
    stop_pending: bool,
    tracks: Vec<TrackCursor>,
    note_offs: Vec<PendingNoteOff>,
}

/// What one `Csd_` sequence slot holds, for status reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceInfo {
    pub id: usize,

    pub kind: u16,
    /// Record `+0x08`: what voice stealing compares.
    pub priority: u8,
    /// Index into the [`SeBankSet`].
    pub bank: usize,

    pub bank_slot: i32,
    /// The SE entry's `+0x10` word, what `StopSe` matches under its mask.
    pub key: u32,
    pub tempo: u8,
    pub retime: u8,
    /// Tick units added per 60 Hz frame.
    pub increment: u32,
    pub tracks: usize,
    pub pending_note_offs: usize,
    /// Ramp 6's current value, `0..=0x7F`: the sequence volume every track's
    /// `+0x29` carries into [`Synth::volumes`]' third stage.
    pub volume: i16,
    /// A fade is walking the volume ramp down, or a zero-fade stop is waiting
    /// for the next frame.
    pub stopping: bool,
}

/// The IOP sound driver: `Csd_`'s sequence slots over `Csm_`'s tracks, voices
/// and free-voice ring.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Synth {
    tracks: Vec<TrackRecord>,
    voices: Vec<VoiceRecord>,
    /// `Csm_ 0x6AC4`-`0x6AF4`: a 49-slot byte ring of released voices, read at
    /// `[0x6AFC]` and written at `[0x6AF8]`. Empty when the two meet.
    free: std::collections::VecDeque<usize>,
    sequences: Vec<Option<SequenceSlot>>,
    /// `[0x6A8C..0x6A8F]`: speaker mode, master fine, master level, master
    /// coarse. Every savestate reads `0, 0, 0x7F, 0`.
    pub speaker_mode: u8,
    pub master_fine: i8,
    pub master_level: u8,
    pub master_coarse: i8,
    events: Vec<VoiceEvent>,
    diagnostics: Vec<Diagnostic>,
    #[serde_as(as = "Option<(lycoris_core::snapshot::StaticStr, _)>")]
    accuracy_gap: Option<(&'static str, String)>,
    /// The caller owns admitted physical wet cores and consumes Mixer buses.
    qualified_reverb: bool,
    /// USA Csm BSS6A4C/6A4E; Csd ordinal35 imports this same generator.
    csm_random: CsmRandom,
}

impl Default for Synth {
    fn default() -> Self {
        Self::new()
    }
}

impl Synth {
    pub fn new() -> Self {
        Self {
            tracks: vec![TrackRecord::default(); TRACK_RECORDS],
            voices: vec![VoiceRecord::default(); VOICE_COUNT],
            // `Csm_ 0x00431C`-`0x004358` fills `[0x6AC5 + i] = i` for i in
            // 0..47 and starts the read cursor there, so a fresh driver hands
            // out 0, 1, ... 47 and thereafter release order.
            free: (0..VOICE_COUNT).collect(),
            sequences: vec![None; SEQUENCE_SLOTS],
            speaker_mode: 0,
            master_fine: 0,
            master_level: 0x7f,
            master_coarse: 0,
            events: Vec::new(),
            diagnostics: Vec::new(),
            accuracy_gap: None,
            qualified_reverb: false,
            csm_random: CsmRandom::default(),
        }
    }

    pub fn events(&self) -> &[VoiceEvent] {
        &self.events
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    /// Enable only after the caller admits the actual native reverb profile
    /// and consumes the physical wet buses. This does not admit unrelated
    /// system, random or modulation commands.
    pub fn set_qualified_reverb(&mut self, enabled: bool) {
        self.qualified_reverb = enabled;
    }
    /// USA Csm2AF8..2B10 stores speaker6A8C and sets global volume-dirty8.
    /// Frame594..5B4 applies that write to every keyed voice. Retain it as
    /// each used track's equivalent volume-dirty2 until the next driver wake.
    /// SB preserves the entire low byte; the source does not mask it to two bits.
    pub fn set_native_speaker_mode(&mut self, mode: u8) {
        self.speaker_mode = mode;
        for track in &mut self.tracks {
            if track.used {
                track.dirty |= 2;
            }
        }
    }
    /// First reached effect this frame that strict synthesis cannot apply.
    pub fn accuracy_gap(&self) -> Option<(&'static str, &str)> {
        self.accuracy_gap
            .as_ref()
            .map(|(finding, detail)| (*finding, detail.as_str()))
    }
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diagnostics)
    }
    pub fn track(&self, index: usize) -> Option<&TrackRecord> {
        self.tracks.get(index)
    }

    pub fn sequence_info(&self, slot: usize) -> Option<SequenceInfo> {
        let sequence = self.sequences.get(slot)?.as_ref()?;
        Some(SequenceInfo {
            id: sequence.id,
            kind: sequence.kind,
            priority: sequence.priority,
            bank: sequence.bank,
            bank_slot: sequence.bank_slot,
            key: sequence.key,
            tempo: sequence.tempo,
            retime: sequence.retime,
            increment: sequence.increment,
            tracks: sequence.tracks.len(),
            pending_note_offs: sequence.note_offs.len(),
            volume: sequence.volume.current(),
            stopping: sequence.stop_pending || sequence.volume.running(),
        })
    }
    /// Csd FindHandle compares the unmarked incarnation, so a volume fade
    /// remains query-live until its actual frame sets stop_pending/bit31.
    pub fn native_handle_active(&self, slot: usize) -> bool {
        self.sequences
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|sequence| !sequence.stop_pending)
    }

    /// Sequences of one type currently playing, the count `Csd_ 0x000604` takes
    /// when a newcomer starts.
    pub fn playing_of_kind(&self, kind: u16) -> usize {
        self.sequences
            .iter()
            .filter(|slot| slot.as_ref().is_some_and(|sequence| sequence.kind == kind))
            .count()
    }
    /// Sequence slots currently holding a record.
    pub fn playing(&self) -> usize {
        self.sequences.iter().filter(|slot| slot.is_some()).count()
    }
    /// Voice slots the driver considers busy.
    pub fn busy_voices(&self) -> usize {
        self.voices.iter().filter(|voice| voice.active).count()
    }

    pub(crate) fn references_bank(&self, bank: usize) -> bool {
        self.sequences
            .iter()
            .flatten()
            .any(|sequence| sequence.bank == bank)
            || self
                .tracks
                .iter()
                .any(|track| track.used && track.bank == bank)
    }

    /// Inline driver plus every owned capacity, including decoded commands,
    /// pending notes and diagnostic text. Immutable bank bytes live elsewhere.
    pub(crate) fn retained_bytes(&self) -> usize {
        let mut bytes = size_of::<Self>()
            .saturating_add(
                self.tracks
                    .capacity()
                    .saturating_mul(size_of::<TrackRecord>()),
            )
            .saturating_add(
                self.voices
                    .capacity()
                    .saturating_mul(size_of::<VoiceRecord>()),
            )
            .saturating_add(self.free.capacity().saturating_mul(size_of::<usize>()))
            .saturating_add(
                self.sequences
                    .capacity()
                    .saturating_mul(size_of::<Option<SequenceSlot>>()),
            )
            .saturating_add(
                self.events
                    .capacity()
                    .saturating_mul(size_of::<VoiceEvent>()),
            )
            .saturating_add(
                self.diagnostics
                    .capacity()
                    .saturating_mul(size_of::<Diagnostic>()),
            );
        for sequence in self.sequences.iter().flatten() {
            bytes = bytes
                .saturating_add(
                    sequence
                        .tracks
                        .capacity()
                        .saturating_mul(size_of::<TrackCursor>()),
                )
                .saturating_add(
                    sequence
                        .note_offs
                        .capacity()
                        .saturating_mul(size_of::<PendingNoteOff>()),
                );
            for cursor in &sequence.tracks {
                bytes = bytes.saturating_add(
                    cursor
                        .commands
                        .capacity()
                        .saturating_mul(size_of::<Command>()),
                );
            }
        }
        for diagnostic in &self.diagnostics {
            bytes = bytes.saturating_add(diagnostic.detail.capacity());
        }
        if let Some((_, detail)) = &self.accuracy_gap {
            bytes = bytes.saturating_add(detail.capacity());
        }
        bytes
    }

    /// Device-free state determining sequence admission, allocation, control
    /// walks and future notes. Source hashes qualify immutable command lists.
    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        use crate::voice::fold_usize;
        for value in [
            self.speaker_mode as u32,
            self.master_fine as u32,
            self.master_level as u32,
            self.master_coarse as u32,
        ] {
            word(value);
        }
        // The legacy false capability retains its previous checkpoint words.
        if self.qualified_reverb {
            word(0x5256_4231);
        }
        word(u32::from(self.csm_random.previous));
        word(u32::from(self.csm_random.current));
        fold_usize(word, self.free.len());
        for index in &self.free {
            fold_usize(word, *index);
        }
        fold_usize(word, self.tracks.len());
        for track in &self.tracks {
            word(u32::from(track.used));
            for value in [
                track.flags as u32,
                track.program,
                track.adsr.keep1 as u32,
                track.adsr.keep2 as u32,
                track.adsr.override1 as u32,
                track.adsr.override2 as u32,
                track.bend as u32,
                track.p8 as u32,
                track.bend_range as u32,
                track.p8_range as u32,
                track.detune as u32,
                track.fine_offset as u32,
                u32::from(track.lfo_delay),
                u32::from(track.lfo_depth),
                u32::from(track.lfo_speed),
                u32::from(track.lfo_fade),
                u32::from(track.random_fine),
                u32::from(track.random_velocity),
                track.volume as u32,
                track.expression as u32,
                track.p6 as u32,
                track.level_a as u32,
                track.level_b as u32,
                track.pressure as u32,
                track.pan as u32,
                track.p7 as u32,
                track.transpose1 as u32,
                track.transpose2 as u32,
                track.reverb_lock as u32,
                track.reverb_send as u32,
                track.portamento_time as u32,
                track.last_note as u32,
                track.priority as u32,
                track.dirty as u32,
            ] {
                word(value);
            }
            fold_usize(word, track.bank);
            word(u32::from(track.spatial.is_some()));
            if let Some(spatial) = track.spatial {
                crate::voice::fold_u64(word, spatial.token);
                word(spatial.left as u32);
                word(spatial.right as u32);
                if spatial.reverb != 0 {
                    word(0x5256_4552);
                    word(u32::from(spatial.reverb));
                }
            }
        }
        fold_usize(word, self.voices.len());
        for voice in &self.voices {
            word(u32::from(voice.active));
            fold_usize(word, voice.sequence);
            fold_usize(word, voice.track);
            for value in [
                voice.note as u32,
                voice.velocity as u32,
                voice.portamento_counter as u32,
                voice.start_note as u32,
                voice.zone_portamento_time as u32,
                voice.zone_fine as u32,
                voice.zone_coarse as u32,
                voice.zone_flags as u32,
                voice.volume_left as u32,
                voice.volume_right as u32,
                voice.art_level as u32,
                voice.art_pan as u32,
                voice.wet as u32,
                voice.level_factor as u32,
                voice.random_fine as u32,
                voice.modulation as u32,
            ] {
                word(value);
            }
            voice.lfo.fold_future(word);
        }
        fold_usize(word, self.sequences.len());
        for sequence in &self.sequences {
            word(u32::from(sequence.is_some()));
            let Some(sequence) = sequence else { continue };
            fold_usize(word, sequence.id);
            fold_usize(word, sequence.bank);
            for value in [
                sequence.kind as u32,
                sequence.priority as u32,
                sequence.bank_slot as u32,
                sequence.key,
                sequence.tempo as u32,
                sequence.retime as u32,
                sequence.increment,
                sequence.accumulator,
                sequence.restore_volume as u32,
                u32::from(sequence.pushed),
                u32::from(sequence.stop_pending),
            ] {
                word(value);
            }
            sequence.volume.fold_future(word);
            sequence.field_volume.fold_future(word);
            fold_usize(word, sequence.tracks.len());
            for cursor in &sequence.tracks {
                fold_usize(word, cursor.commands.len());
                fold_usize(word, cursor.record);
                fold_usize(word, cursor.pc);
                word(cursor.wait);
                fold_usize(word, cursor.depth);
                word(cursor.counter as u32);
                word(u32::from(cursor.gate_probability));
                word(cursor.gate_drift as u32);
                word(u32::from(cursor.ended));
                for frame in &cursor.stack {
                    fold_usize(word, frame.pc);
                    word(frame.counter as u32);
                }
            }
            fold_usize(word, sequence.note_offs.len());
            for pending in &sequence.note_offs {
                fold_usize(word, pending.track);
                word(pending.note as u32);
                word(pending.remaining);
            }
        }
    }

    fn report(&mut self, code: &'static str, detail: String) {
        let finding = match code {
            "se.reverb.wet_not_synthesised" => Some("MA05"),
            "se.status.a0_undecoded"
            | "se.status.system_undecoded"
            | "se.gate_humanise.unsupported"
            | "se.random.unsupported"
            | "se.lfo.unsupported" => Some("MA06"),
            _ => None,
        };
        if self.accuracy_gap.is_none()
            && let Some(finding) = finding
        {
            self.accuracy_gap = Some((finding, detail.clone()));
        }
        if self.diagnostics.len() < 4096 {
            self.diagnostics.push(Diagnostic { code, detail });
        }
    }

    // --- starting and stopping ---------------------------------------------

    /// Start one sequence record, the `PlaySe` path.
    ///
    /// Returns the `Csd_` slot it took, or `None` when no slot or no track
    /// range was free. The container is parsed here, once per sound; a note-on
    /// afterwards costs a program lookup and a slice.
    pub fn play_se(&mut self, banks: &SeBankSet, request: &PlaySe) -> io::Result<Option<usize>> {
        // The resident -1/record0 helper also supplies source voice lengths.
        // A prepared dialogue alias takes the file route; retain that helper.
        let file = matches!(request.bank, -2 | -3)
            || (request.bank == -1 && banks.file_index(-1, request.id).is_some());
        let Some(bank_index) = (if file {
            banks.file_index(request.bank, request.id)
        } else {
            banks.index_of_slot(request.bank)
        }) else {
            self.report(
                "se.bank.not_resident",
                format!("PlaySe bank {} is not loaded", request.bank),
            );
            return Ok(None);
        };
        let bank = banks
            .bank(bank_index)
            .ok_or_else(|| invalid("SE bank index left the set"))?;
        let container = bank.container()?;
        let id = if file {
            0
        } else {
            usize::try_from(request.id).map_err(|_| invalid("PlaySe id out of range"))?
        };
        let record = container.sequence_record(id)?;
        let mut cursors = Vec::new();
        cursors.try_reserve(usize::from(record.track_count))?;
        for index in 0..record.track_offsets.len() {
            // Csd_ 0x000890 skips a null stream and 0x0010B4 counts it as ended.
            if record.track_absent(index) {
                cursors.push(TrackCursor {
                    commands: Vec::new(),
                    record: 0,
                    pc: 0,
                    wait: 0,
                    stack: [LoopFrame::default(); LOOP_DEPTH],
                    depth: 0,
                    counter: 0,
                    gate_probability: 0,
                    gate_drift: 0,
                    ended: true,
                });
                continue;
            }
            let track = container.track(&record, index)?;
            if track.truncated {
                self.report(
                    "se.track.truncated",
                    format!("bank {} id {id} track {index} decoded short", request.bank),
                );
            }
            cursors.push(TrackCursor {
                commands: track.commands,
                record: 0,
                pc: 0,
                wait: 0,
                stack: [LoopFrame::default(); LOOP_DEPTH],
                depth: 0,
                counter: 0,
                gate_probability: 0,
                gate_drift: 0,
                ended: false,
            });
        }
        let Some(slot) = self.sequences.iter().position(Option::is_none) else {
            self.report(
                "se.slot.exhausted",
                format!("all {SEQUENCE_SLOTS} sequence slots are busy"),
            );
            return Ok(None);
        };
        // Csd_ PlaySe calls the same-type policy at 0x004C94, after
        // selecting a free sequence slot and before reserving track records.
        if !self.admit_sequence_kind(record.field_06, record.field_08) {
            return Ok(None);
        }
        let Some(base) = self.reserve_tracks(cursors.len()) else {
            self.report(
                "se.tracks.exhausted",
                format!("no run of {} free track records", cursors.len()),
            );
            return Ok(None);
        };
        for (index, cursor) in cursors.iter_mut().enumerate() {
            cursor.record = base + index;
            let track = TrackRecord {
                spatial: request.spatial,
                p6: request.params.p6,
                p7: request.params.p7,
                p8: request.params.p8,
                priority: record.field_08,
                bank: bank_index,
                used: true,
                ..TrackRecord::default()
            };
            self.tracks[base + index] = track;
        }
        if request.positional && request.spatial.is_none() {
            self.report(
                "se.positional.undecoded",
                format!(
                    "PlaySe with a character node (packed {:#010x}) needs calc3 d volume (D005); the sound plays at the script's own level and pan",
                    request.packed
                ),
            );
        }
        self.sequences[slot] = Some(SequenceSlot {
            id,
            kind: record.field_06,
            priority: record.field_08,
            bank: bank_index,
            bank_slot: request.bank,

            key: request.packed | 0x8000_0000,
            tempo: record.tempo,
            retime: DEFAULT_RETIME,
            increment: tick_increment(record.tempo, DEFAULT_RETIME),
            accumulator: 0,

            volume: LevelRamp::settled(VOLUME_RAMP_FULL),
            field_volume: LevelRamp::settled(i16::from(request.params.p6)),
            restore_volume: request.params.p6,
            pushed: false,
            stop_pending: false,
            tracks: cursors,
            note_offs: Vec::new(),
        });
        Ok(Some(slot))
    }

    /// Actual Csi/Csd PlaySe argument7 seeds Csm track's initial reverb lock
    /// and send. The EE bound path sets bit7; the unbound path supplies zero.
    /// No note executes until frame(), so this runs before its first key-on.
    pub fn play_native_se(
        &mut self,
        banks: &SeBankSet,
        request: &PlaySe,
        reverb: u8,
    ) -> io::Result<Option<usize>> {
        let slot = self.play_se(banks, request)?;
        if let Some(slot) = slot {
            let sequence = self
                .sequences
                .get(slot)
                .and_then(Option::as_ref)
                .ok_or_else(|| invalid("admitted native sequence was not published"))?;
            if reverb & 0x80 != 0 {
                // Csm TrackInit0x4558..0x4578 only overrides the cold
                // track when argument7 carries the bit7 trigger.
                for cursor in &sequence.tracks {
                    let track = &mut self.tracks[cursor.record];
                    track.reverb_lock = 1;
                    track.reverb_send = reverb & 0x7f;
                }
            }
        }
        Ok(slot)
    }

    /// Csd_ 0x000604..0x000708: bound same-type polyphony. Type zero
    /// bypasses the limit; positive types below 0x300 allow type/16 voices
    /// (at least one). The comparison uses signed priority bytes and retains
    /// the first strictly greatest priority, unlike Csm_'s SPU voice stealing.
    fn admit_sequence_kind(&mut self, kind: u16, priority: u8) -> bool {
        if kind == 0 {
            return true;
        }
        let signed_kind = i32::from(kind as i16);
        let quotient = signed_kind / 16;
        let limit = if signed_kind >= 0x300 || quotient == 0 {
            1
        } else {
            quotient
        };
        let mut count = 0i32;
        let mut worst_priority = 0i8;
        let mut victim = None;
        for (slot, sequence) in self.sequences.iter().enumerate() {
            let Some(sequence) = sequence.as_ref() else {
                continue;
            };
            if sequence.stop_pending || sequence.kind != kind {
                continue;
            }
            count += 1;
            let candidate = sequence.priority as i8;
            if candidate > worst_priority {
                worst_priority = candidate;
                victim = Some(slot);
            }
        }
        if count < limit {
            return true;
        }
        if (priority as i8) > worst_priority {
            self.report(
                "se.type.priority_refused",
                format!("type {kind:#06x} reached its native polyphony limit {limit}"),
            );
            return false;
        }
        if let Some(slot) = victim {
            // Native marks bit31; the next frame tears down the older slot.
            self.begin_stop(slot, 0);
        }
        true
    }

    /// First-fit run of free `Csm_` track records.
    fn reserve_tracks(&self, count: usize) -> Option<usize> {
        if count == 0 || count > TRACK_RECORDS {
            return None;
        }
        (0..=TRACK_RECORDS - count)
            .find(|base| (0..count).all(|offset| !self.tracks[base + offset].used))
    }

    pub fn stop_se(&mut self, key: u32, mask: u32, fade: u32) -> usize {
        let matched: Vec<usize> = (0..self.sequences.len())
            .filter(|slot| {
                self.sequences[*slot]
                    .as_ref()
                    .is_some_and(|sequence| sequence.key & mask == key)
            })
            .collect();
        for slot in &matched {
            self.begin_stop(*slot, fade);
        }
        matched.len()
    }

    pub fn stop_type_se(&mut self, class: u32, fade: u32) -> usize {
        self.stop_se((class & 7) << 28, 0x7000_0000, fade)
    }

    /// USA2DDFF0/2DDF70 excludes class5; driver12DD50/12DC90 is idempotent
    /// per live handle. New SE have no push latch and remain audible in Camp.
    /// RPC21 -> Csi574 -> Csd512C writes ramp0 target/duration, not ramp6.
    pub fn stack_se(&mut self, pushed: bool, fade: u32) -> usize {
        let mut matched = 0;
        for sequence in self.sequences.iter_mut().flatten() {
            if (pushed && ((sequence.key >> 28) & 7) == 5) || sequence.pushed == pushed {
                continue;
            }
            sequence.pushed = pushed;
            sequence.field_volume.to(
                if pushed {
                    0
                } else {
                    i16::from(sequence.restore_volume)
                },
                fade as u16,
            );
            matched += 1;
        }
        matched
    }

    /// Csi/Csd operate on one resolved incarnation. EE already performs its
    /// class gate; repeating the manager-wide class5 exclusion here is wrong.
    pub fn stack_native_se(&mut self, slot: usize, pushed: bool, fade: u16) -> io::Result<()> {
        let sequence = self
            .sequences
            .get_mut(slot)
            .and_then(Option::as_mut)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "native stack references no live sequence slot",
                )
            })?;
        if sequence.pushed != pushed {
            sequence.pushed = pushed;
            sequence.field_volume.to(
                if pushed {
                    0
                } else {
                    i16::from(sequence.restore_volume)
                },
                fade,
            );
        }
        Ok(())
    }

    /// Native StopSe targets a resolved handle, even when multiple sequences
    /// have the same SE key. Ramp/zero-stop processing remains frame-driven.
    pub fn stop_native_se(&mut self, slot: usize, fade: u16) -> io::Result<()> {
        if self.sequences.get(slot).and_then(Option::as_ref).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native stop references no live sequence slot",
            ));
        }
        self.begin_stop(slot, u32::from(fade));
        Ok(())
    }

    pub fn stop_bank_type_se(&mut self, bank: i32, fade: u32) -> usize {
        let matched: Vec<usize> = (0..self.sequences.len())
            .filter(|slot| {
                self.sequences[*slot]
                    .as_ref()
                    .is_some_and(|sequence| sequence.bank_slot & 0xff == bank & 0xff)
            })
            .collect();
        for slot in &matched {
            self.begin_stop(*slot, fade);
        }
        matched.len()
    }

    pub fn fadeout_all_se(&mut self, fade: u32) -> usize {
        self.stop_se(0, 0, fade)
    }

    /// The pre-`StopSe`-decode name for [`Self::fadeout_all_se`], kept so a
    /// caller that meant "stop everything" still reads that way.
    pub fn stop_all(&mut self, fade: u32) {
        self.fadeout_all_se(fade);
    }

    fn begin_stop(&mut self, slot: usize, fade: u32) {
        let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        if fade == 0 {
            sequence.stop_pending = true;
            return;
        }
        let duration = u16::try_from(fade).unwrap_or(u16::MAX);
        sequence.volume.to(0, duration);
    }

    /// Stop one sequence slot: key off its voices and release its tracks.
    pub fn end_sequence(&mut self, slot: usize) {
        if self.sequences.get(slot).and_then(Option::as_ref).is_none() {
            return;
        }
        for index in 0..self.voices.len() {
            if self.voices[index].active && self.voices[index].sequence == slot {
                self.release_voice(index);
                self.events.push(VoiceEvent::Stolen { voice: index });
            }
        }
        if let Some(Some(sequence)) = self.sequences.get(slot) {
            for cursor in &sequence.tracks {
                if let Some(record) = self.tracks.get_mut(cursor.record) {
                    *record = TrackRecord::default();
                }
            }
        }
        self.sequences[slot] = None;
        self.events.push(VoiceEvent::SequenceEnd { sequence: slot });
    }

    // --- the free-voice ring, `Csm_ sub_0038D0` ----------------------------

    /// Push a voice back on the ring, `Csm_ sub_0036F4` `0x0037B4`.
    fn release_voice(&mut self, voice: usize) {
        if let Some(record) = self.voices.get_mut(voice) {
            if !record.active {
                return;
            }
            *record = VoiceRecord::default();
        }
        if !self.free.contains(&voice) && self.free.len() < VOICE_COUNT {
            self.free.push_back(voice);
        }
    }

    /// `Csm_ sub_0038D0`: pop the free ring; when it is empty, find the voice
    /// whose track priority byte is numerically greatest — ties resolved to the
    /// **highest** voice index, because the scan keeps updating on `>=` — and
    /// steal it only when the new note's priority is strictly smaller.
    fn allocate_voice(&mut self, priority: u8) -> Option<usize> {
        if let Some(voice) = self.free.pop_front() {
            return Some(voice);
        }
        let mut worst = 0usize;
        let mut worst_priority = 0u8;
        for index in 0..self.voices.len() {
            let candidate = self.tracks[self.voices[index].track].priority;
            if candidate >= worst_priority {
                worst_priority = candidate;
                worst = index;
            }
        }
        if priority >= worst_priority {
            return None;
        }
        self.release_voice(worst);
        self.events.push(VoiceEvent::Stolen { voice: worst });
        self.free.pop_front()
    }

    // --- the frame and tick clocks -----------------------------------------

    /// Drop the previous frame's events.
    ///
    /// Call this **before** the frame's `PlaySe`/`StopSe` requests, because
    /// those push events of their own — a stop keys off live voices — and the
    /// mixer must see them alongside the frame's. `frame` deliberately does not
    /// clear, so a stop that arrives before it is not silently lost.
    pub fn begin_frame(&mut self) {
        self.events.clear();
        self.accuracy_gap = None;
    }

    /// One 60 Hz engine frame: advance every sequence clock, run the ticks it
    /// crosses, then recompute the dirty voices as the frame routine does
    /// (`Csm::7` `0x0001B4`). Returns every event of this frame, in order,
    /// including any [`Self::begin_frame`] left in place.
    pub fn frame(&mut self, banks: &SeBankSet) -> &[VoiceEvent] {
        for slot in 0..self.sequences.len() {
            // `Csd_ 0x0000FC`-`0x000120`: the walk reads `[slot+0x00]` first,
            // and a negative word — the stop bit — runs the teardown instead
            // of the slot's frame. A stop set during this frame is therefore
            // seen here, before any tick of it runs.
            if self
                .sequences
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|sequence| sequence.stop_pending)
            {
                self.end_sequence(slot);
                continue;
            }
            // `Csd_ 0x00012C`: `sub_0224` steps the seven ramps before the
            // tick loop. Ramp0 is the retained PushSE/PopSE volume, ramp6
            // the separate stop fade. Only ramp6 reaching zero tears down.
            self.step_field_volume_ramp(slot);
            self.step_volume_ramp(slot);
            let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            sequence.accumulator += sequence.increment;
            let mut ticks = 0;
            while let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) {
                if sequence.accumulator < TICK_UNIT {
                    break;
                }
                sequence.accumulator -= TICK_UNIT;
                self.sequence_tick(banks, slot);
                ticks += 1;
                if ticks > 64 {
                    break;
                }
            }
            self.retire_if_finished(slot);
        }
        self.refresh_dirty_voices();
        &self.events
    }

    /// `Csd_ sub_0224`'s ramp-6 arm, `0x0003B0`-`0x000468`.
    ///
    /// While the ramp is running — and once more on the frame it lands — the
    /// value goes to every track of the slot as controller `0x12`
    /// (`Csm_ 0x0022AC`: track `+0x29`, dirty bit 1). When it lands on target
    /// zero the slot's stop bit is set (`0x0003D8`-`0x0003F4`), which the next
    /// frame's walk turns into a teardown.
    fn step_volume_ramp(&mut self, slot: usize) {
        let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        let state = sequence.volume.step();
        if state == RampState::Idle {
            return;
        }
        let level = sequence.volume.current().clamp(0, 0xff) as u8;
        let landed_at_zero = state == RampState::Finished && sequence.volume.target() == 0;
        let records: Vec<usize> = sequence.tracks.iter().map(|cursor| cursor.record).collect();
        if landed_at_zero {
            sequence.stop_pending = true;
        }
        for record in records {
            if let Some(track) = self.tracks.get_mut(record) {
                track.level_b = level;
                track.dirty |= 0x02;
            }
        }
    }

    fn step_field_volume_ramp(&mut self, slot: usize) {
        let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        if sequence.field_volume.step() == RampState::Idle {
            return;
        }
        let level = sequence.field_volume.current() as u8;
        for cursor in &sequence.tracks {
            self.tracks[cursor.record].p6 = level;
            self.tracks[cursor.record].dirty |= 2;
        }
    }

    /// `Csd_ 0x000154..0x000160`: expire prior gates before processing tracks.
    /// A newly scheduled gate must not lose a tick on its own note-on frame.
    fn sequence_tick(&mut self, banks: &SeBankSet, slot: usize) {
        let track_count = match self.sequences.get(slot).and_then(Option::as_ref) {
            Some(sequence) => sequence.tracks.len(),
            None => return,
        };
        self.note_off_tick(slot);
        for track in 0..track_count {
            self.track_tick(banks, slot, track);
        }
    }

    fn track_tick(&mut self, banks: &SeBankSet, slot: usize, track: usize) {
        let mut executed = 0usize;
        loop {
            let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
                return;
            };
            let Some(cursor) = sequence.tracks.get_mut(track) else {
                return;
            };
            if cursor.ended {
                return;
            }
            if cursor.wait > 0 {
                cursor.wait -= 1;
                return;
            }
            let Some(command) = cursor.commands.get(cursor.pc).copied() else {
                cursor.ended = true;
                return;
            };
            cursor.pc += 1;
            cursor.wait = command.delay;
            executed += 1;
            self.execute(banks, slot, track, &command);
            let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
                return;
            };
            let Some(cursor) = sequence.tracks.get_mut(track) else {
                return;
            };
            if cursor.ended {
                return;
            }
            if cursor.wait > 0 {
                cursor.wait -= 1;
                return;
            }
            if executed >= COMMANDS_PER_TICK {
                cursor.ended = true;
                self.report(
                    "se.track.runaway",
                    format!(
                        "sequence slot {slot} track {track} ran {COMMANDS_PER_TICK} \
                         zero-delay commands in one tick and was stopped"
                    ),
                );
                return;
            }
        }
    }

    fn execute(&mut self, banks: &SeBankSet, slot: usize, track: usize, command: &Command) {
        match command.kind {
            CommandKind::GatedNote {
                note,
                gate,
                velocity,
            } => {
                if velocity == 0 {
                    self.note_off(slot, track, note);
                } else if gate == 0 {
                    // `Csd_` turns a zero gate into status `0x91`, which selects
                    // only zones whose flag bit 7 is set.
                    self.note_on(banks, slot, track, note, velocity, true);
                } else {
                    // Csd0B04 calls0ED0 before refreshing even a repeated note.
                    let gate = self.humanise_gate(slot, track, gate);
                    if !self.refresh_gate(slot, track, note, gate) {
                        self.note_on(banks, slot, track, note, velocity, false);
                        self.schedule_note_off(slot, track, note, gate);
                    }
                }
            }
            CommandKind::NoteOff { note, .. } => self.note_off(slot, track, note),
            CommandKind::NoteOn {
                note,
                velocity,
                alternate,
            } => {
                if velocity == 0 {
                    self.note_off(slot, track, note);
                } else {
                    self.note_on(banks, slot, track, note, velocity, alternate);
                }
            }
            CommandKind::Aftertouch { .. } => self.report(
                "se.status.a0_undecoded",
                format!(
                    "status 0xA0 at offset {:#x} is not modelled",
                    command.offset
                ),
            ),
            CommandKind::Control {
                controller,
                value,
                sequencer,
            } => match sequencer {
                Some(kind) => self.sequencer_control(slot, track, kind, value),
                None => self.controller(slot, track, controller, value),
            },
            CommandKind::ProgramChange { program, .. } => {
                let Some(record) = self.track_record_mut(slot, track) else {
                    return;
                };
                // `Csm_ 0x002888`: the low 14 bits replace the program's low
                // bits and the ADSR mask pair is reset (`0x002E3C`-`0x002E6C`).
                record.program = (record.program & !0x3ff) | u32::from(program);
                record.adsr.reset();
                record.dirty |= 0x0c;
            }
            CommandKind::ChannelPressure { data1, .. } => {
                if let Some(record) = self.track_record_mut(slot, track) {
                    // `Csm_ 0x002928` takes the first data byte masked to seven
                    // bits, not the second.
                    record.pressure = data1 & 0x7f;
                    record.dirty |= 0x02;
                }
            }
            CommandKind::PitchBend { value } => {
                if let Some(record) = self.track_record_mut(slot, track) {
                    record.bend = value;
                    record.dirty |= 0x01;
                }
            }
            CommandKind::PitchOffset { value } => {
                if let Some(record) = self.track_record_mut(slot, track) {
                    record.p8 = value;
                    record.dirty |= 0x01;
                }
            }
            CommandKind::System { data1, data2 } => self.report(
                "se.status.system_undecoded",
                format!(
                    "system status {:#04x} {data1:#04x} {data2:#04x} sets a master \
                     or reverb global this port does not model",
                    command.status
                ),
            ),
        }
    }

    fn track_record_mut(&mut self, slot: usize, track: usize) -> Option<&mut TrackRecord> {
        let index = self
            .sequences
            .get(slot)?
            .as_ref()?
            .tracks
            .get(track)?
            .record;
        self.tracks.get_mut(index)
    }

    fn track_index(&self, slot: usize, track: usize) -> Option<usize> {
        Some(
            self.sequences
                .get(slot)?
                .as_ref()?
                .tracks
                .get(track)?
                .record,
        )
    }

    /// `Csd_ .rodata 0x5B30`: the six controllers `Csd_` handles itself and
    /// never forwards to `Csm_`.
    fn sequencer_control(&mut self, slot: usize, track: usize, kind: Sequencer, value: u8) {
        match kind {
            Sequencer::Retime => {
                if let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) {
                    sequence.retime = value;
                    sequence.increment = tick_increment(sequence.tempo, value);
                }
            }
            Sequencer::GateHumanise => {
                if let Some(cursor) = self.cursor_mut(slot, track) {
                    cursor.gate_probability = value;
                }
            }
            Sequencer::LoopStart => {
                let Some(cursor) = self.cursor_mut(slot, track) else {
                    return;
                };
                if cursor.depth >= LOOP_DEPTH {
                    return;
                }
                let pc = cursor.pc;
                cursor.stack[cursor.depth] = LoopFrame { pc, counter: 0xff };
                cursor.depth += 1;
            }
            Sequencer::LoopEnd => {
                let Some(cursor) = self.cursor_mut(slot, track) else {
                    return;
                };
                if cursor.depth == 0 {
                    return;
                }
                let top = cursor.depth - 1;
                if cursor.stack[top].counter == 0xff {
                    cursor.stack[top].counter = value;
                }
                if cursor.stack[top].counter == 0 {
                    // `0x7D 0` never leaves: the counter stays zero and the
                    // handler jumps back every pass (`Csd_ 0x000D3C`).
                    cursor.pc = cursor.stack[top].pc;
                    return;
                }
                cursor.stack[top].counter -= 1;
                if cursor.stack[top].counter != 0 {
                    cursor.pc = cursor.stack[top].pc;
                } else {
                    cursor.depth -= 1;
                }
            }
            Sequencer::Counter => {
                if let Some(cursor) = self.cursor_mut(slot, track) {
                    cursor.counter = cursor.counter.wrapping_add(1);
                }
            }
            Sequencer::EndOfTrack => {
                if let Some(cursor) = self.cursor_mut(slot, track) {
                    cursor.ended = true;
                }
            }
        }
    }

    fn cursor_mut(&mut self, slot: usize, track: usize) -> Option<&mut TrackCursor> {
        self.sequences
            .get_mut(slot)?
            .as_mut()?
            .tracks
            .get_mut(track)
    }

    /// `Csm_ .rodata 0x5820`, one word per controller number `0x00..0x6A`.
    fn controller(&mut self, slot: usize, track: usize, controller: u8, value: u8) {
        if let Some(record) = self.track_record_mut(slot, track) {
            // The eight ADSR controllers edit the keep/override pair rather
            // than a register (`Csm_ 0x0023A0`..`0x002588`).
            if record.adsr.write(controller, value) {
                record.dirty |= 0x0c;
                return;
            }
            match controller {
                0x01 => record.lfo_depth = value,
                0x02 => record.lfo_delay = u16::from(value),
                0x03 => record.lfo_speed = value,
                0x04 => record.lfo_fade = value,
                0x05 => record.portamento_time = value,
                0x07 => {
                    record.volume = value;
                    record.dirty |= 0x02;
                }
                0x08 => {
                    record.flags = (record.flags & !0x08) | if value != 0 { 0x08 } else { 0 };
                }
                0x0a => {
                    record.pan = value;
                    record.dirty |= 0x02;
                }
                0x0b => {
                    record.expression = value;
                    record.dirty |= 0x02;
                }
                0x0c => {
                    record.detune = (i16::from(value) - 0x40) as i8;
                    record.dirty |= 0x01;
                }
                0x0d => record.random_fine = value,
                0x17 => record.random_velocity = value,
                // The five registers `Csd_`'s own ramps drive. No SEQW record
                // in either corpus sends them, but the sequence-level fade and
                // the `PlaySe` operands arrive as exactly these messages
                // (`Csd_ .rodata 0x5AF8`), so the handlers are the module's.
                0x0e => {
                    // `Csm_ 0x0021E8`: track `+0x27`, which is `p6`.
                    record.p6 = value;
                    record.dirty |= 0x02;
                }
                0x0f => {
                    // `Csm_ 0x002214`: track `+0x2C`, which is `p7`.
                    record.p7 = value;
                    record.dirty |= 0x02;
                }
                0x10 => {
                    // `Csm_ 0x002240`: track `+0x28`.
                    record.level_a = value;
                    record.dirty |= 0x02;
                }
                0x11 => {
                    // `Csm_ 0x00226C`: track `+0x1F`, the fine offset, as
                    // `value - 0x40`; this one sets the pitch dirty bit.
                    record.fine_offset = (i16::from(value) - 0x40) as i8;
                    record.dirty |= 0x01;
                }
                0x12 => {
                    // `Csm_ 0x0022AC`: track `+0x29`, the sequence volume.
                    record.level_b = value;
                    record.dirty |= 0x02;
                }
                0x13 => record.bend_range = value,
                0x14 => record.p8_range = value,
                0x15 => {
                    record.transpose1 = value as i8;
                    record.dirty |= 0x01;
                }
                0x16 => {
                    record.transpose2 = value as i8;
                    record.dirty |= 0x01;
                }
                0x20 => {
                    record.program =
                        (record.program & 0xffe0_3fff) | (u32::from(value & 0x1f) << 14);
                    record.dirty |= 0x08;
                }
                0x41 => {
                    record.flags = (record.flags & !0x20) | if value != 0 { 0x20 } else { 0 };
                }
                0x5b => {
                    if record.reverb_lock == 0 {
                        record.reverb_send = value;
                    }
                }
                0x5c => {
                    record.reverb_lock = 1;
                    record.reverb_send = value;
                }
                _ => {}
            }
        }
        match controller {
            0x5b | 0x5c if value != 0 && value != 0x7f && !self.qualified_reverb => self.report(
                "se.reverb.partial",
                format!(
                    "reverb send {value} splits the note into two dry voices; the \
                     SPU2 wet return is not synthesised"
                ),
            ),
            _ => {}
        }
    }

    // --- notes --------------------------------------------------------------

    /// USA Csd0ED0: signed word guards, then chance and (only at zero
    /// drift) direction draws through imported Csm50F0. Wrap native word/byte stores.
    fn humanise_gate(&mut self, slot: usize, track: usize, gate: u32) -> u32 {
        let Some(cursor) = self
            .sequences
            .get(slot)
            .and_then(Option::as_ref)
            .and_then(|sequence| sequence.tracks.get(track))
        else {
            return gate;
        };
        let (probability, wait, drift) = (cursor.gate_probability, cursor.wait, cursor.gate_drift);
        if probability == 0 || (wait as i32) < 6 || (gate as i32) < 6 {
            return gate;
        }
        if self.csm_random.draw(100) >= i32::from(probability) {
            return gate;
        }
        let step = if drift == 0 {
            if self.csm_random.draw(2) != 0 { 1 } else { -1 }
        } else if drift > 0 {
            -1
        } else {
            1
        };
        if let Some(cursor) = self.cursor_mut(slot, track) {
            cursor.wait = wait.wrapping_add_signed(step);
            cursor.gate_drift = drift.wrapping_add(step as i8);
        }
        gate.wrapping_add_signed(step)
    }

    fn refresh_gate(&mut self, slot: usize, track: usize, note: u8, gate: u32) -> bool {
        let Some(record) = self.track_index(slot, track) else {
            return false;
        };
        let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
            return false;
        };
        for entry in &mut sequence.note_offs {
            if entry.track == record && entry.note == note {
                entry.remaining = gate;
                return true;
            }
        }
        false
    }

    fn schedule_note_off(&mut self, slot: usize, track: usize, note: u8, gate: u32) {
        let Some(record) = self.track_index(slot, track) else {
            return;
        };
        let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        if sequence.note_offs.len() >= NOTE_OFF_ENTRIES {
            self.report(
                "se.note_off_table.full",
                format!("sequence slot {slot} exceeded {NOTE_OFF_ENTRIES} pending note-offs"),
            );
            return;
        }
        sequence.note_offs.push(PendingNoteOff {
            track: record,
            note,
            remaining: gate,
        });
    }

    fn note_off_tick(&mut self, slot: usize) {
        let mut fired: Vec<(usize, u8)> = Vec::new();
        if let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) {
            sequence.note_offs.retain_mut(|entry| {
                entry.remaining = entry.remaining.saturating_sub(1);
                if entry.remaining == 0 {
                    fired.push((entry.track, entry.note));
                    false
                } else {
                    true
                }
            });
        }
        for (record, note) in fired {
            self.key_off_record(record, note);
        }
    }

    fn note_off(&mut self, slot: usize, track: usize, note: u8) {
        let Some(record) = self.track_index(slot, track) else {
            return;
        };
        if let Some(sequence) = self.sequences.get_mut(slot).and_then(Option::as_mut) {
            sequence
                .note_offs
                .retain(|entry| !(entry.track == record && entry.note == note));
        }
        self.key_off_record(record, note);
    }

    /// `Csm_ 0x001C84`: every voice of that track playing that note keys off.
    fn key_off_record(&mut self, record: usize, note: u8) {
        for index in 0..self.voices.len() {
            let voice = self.voices[index];
            if voice.active && voice.track == record && voice.note == note {
                self.events.push(VoiceEvent::KeyOff { voice: index });
                self.release_voice(index);
            }
        }
    }

    /// `Csm_ 0x001CA0`: allocate one voice per matching zone, in chain order,
    /// doubling for a partial reverb send.
    fn note_on(
        &mut self,
        banks: &SeBankSet,
        slot: usize,
        track: usize,
        note: u8,
        velocity: u8,
        alternate: bool,
    ) {
        let Some(record) = self.track_index(slot, track) else {
            return;
        };
        if self.tracks[record].muted() {
            self.events.push(VoiceEvent::Dropped {
                sequence: slot,
                track,
                note,
                reason: DropReason::Muted,
            });
            return;
        }
        let home = self.tracks[record].bank;
        // Program resolution compares the entire requested word to the unsigned 16-bit bank record.
        // Controller 0x20 contributes bits 14..18; masking them off loses valid bank selections.
        // Requests above 0xFFFF cannot match.
        let program_word = self.tracks[record].program;
        let resolved = u16::try_from(program_word)
            .ok()
            .and_then(|program| banks.resolve(home, program));
        let Some((bank_index, entry)) = resolved else {
            self.events.push(VoiceEvent::Dropped {
                sequence: slot,
                track,
                note,
                reason: DropReason::ProgramNotResident,
            });
            return;
        };
        let program = entry.program;
        let zones: Vec<Zone> = entry
            .zones
            .iter()
            .copied()
            .filter(|zone| zone.contains(note, velocity, alternate))
            .collect();
        if zones.is_empty() {
            self.events.push(VoiceEvent::Dropped {
                sequence: slot,
                track,
                note,
                reason: DropReason::NoZone,
            });
            return;
        }
        for zone in zones {
            let send = self.tracks[record].reverb_send;
            let start = StartVoice {
                slot,
                track,
                record,
                bank_index,
                program,
                note,
                velocity,
            };
            if (1..=0x7e).contains(&send) {
                // `Csm_ 0x001DA8`-`0x001EA8`: the wet-routed voice first.
                self.start_voice(banks, &start, &zone, 0x7f, send);
                self.start_voice(banks, &start, &zone, 0, 0x7f - send);
            } else {
                self.start_voice(banks, &start, &zone, send, 0x7f);
            }
        }
        self.tracks[record].last_note = note;
        self.tracks[record].dirty |= if alternate { 0x07 } else { 0x0f };
    }

    fn start_voice(
        &mut self,
        banks: &SeBankSet,
        start: &StartVoice,
        zone: &Zone,
        wet: u8,
        level_factor: u8,
    ) {
        let StartVoice {
            slot,
            track,
            record,
            bank_index,
            program,
            note,
            velocity,
        } = *start;
        let Some(bank) = banks.bank(bank_index) else {
            return;
        };
        let Some(body_start) = zone
            .sample_offset
            .filter(|_| bank.zone_body(zone).is_some())
        else {
            self.events.push(VoiceEvent::Dropped {
                sequence: slot,
                track,
                note,
                reason: DropReason::NoBody,
            });
            return;
        };
        let priority = self.tracks[record].priority;
        let Some(index) = self.allocate_voice(priority) else {
            self.events.push(VoiceEvent::Dropped {
                sequence: slot,
                track,
                note,
                reason: DropReason::NoVoice,
            });
            return;
        };
        // Csm30E8..321C executes only after allocation succeeds. Zone
        // admission already used the original velocity; wet/dry calls each draw.
        let track_state = self.tracks[record];
        let mut velocity = velocity;
        if track_state.random_velocity != 0 && velocity != 0 {
            let range = i32::from(track_state.random_velocity);
            let variation = self.csm_random.draw(range) - (range >> 1);
            velocity = (i32::from(velocity) + shift_toward_zero(variation * i32::from(velocity), 7))
                .clamp(1, 127) as u8;
        }
        let random_fine = if track_state.random_fine != 0 {
            let range = i32::from(track_state.random_fine);
            (self.csm_random.draw(range) - (range >> 1)) as i8
        } else {
            0
        };
        self.voices[index] = VoiceRecord {
            active: true,
            sequence: slot,
            track: record,
            note,
            velocity,
            portamento_counter: 0,
            start_note: self.tracks[record].last_note,
            // Default articulation at Csm .rodata 0x57E8 has byte +8 = 4.
            zone_portamento_time: zone.articulation.portamento_time.unwrap_or(4),
            zone_fine: zone.fine,
            zone_coarse: zone.coarse,
            zone_flags: zone.flags,
            volume_left: zone.volume_left,
            volume_right: zone.volume_right,
            art_level: zone.articulation.level,
            art_pan: zone.articulation.pan,
            wet,
            level_factor,
            random_fine,
            lfo: LfoState::new(track_state.lfo_delay),
            modulation: 0,
        };
        let (adsr1, adsr2) = self.tracks[record]
            .adsr
            .apply(zone.articulation.adsr1, zone.articulation.adsr2);
        let (pitch, pitch_note) = self.pitch_and_note(index);
        self.voices[index].lfo.set_pitch(pitch, pitch_note);
        let (voll, volr) = self.volumes(index);
        if wet != 0 && !self.qualified_reverb {
            self.report(
                "se.reverb.wet_not_synthesised",
                format!("voice {index} routed wet at {wet}; no SPU2 reverb is rendered"),
            );
        }
        self.events.push(VoiceEvent::KeyOn {
            voice: index,
            sequence: slot,
            track,
            note,
            velocity,
            program,
            zone_offset: zone.offset,
            key: VoiceKeyOn {
                body_bank: bank_index,
                body_start,
                pitch,
                adsr1,
                adsr2,
                voll,
                volr,
                wet: wet != 0,
            },
        });
    }

    /// The mixer tells the driver a voice's envelope reached silence, so the
    /// free ring gets it back in the order the hardware would.
    pub fn retire_voice(&mut self, voice: usize) {
        self.release_voice(voice);
    }

    fn retire_if_finished(&mut self, slot: usize) {
        let done = match self.sequences.get(slot).and_then(Option::as_ref) {
            Some(sequence) => {
                sequence.tracks.iter().all(|cursor| cursor.ended)
                    && sequence.note_offs.is_empty()
                    && !self
                        .voices
                        .iter()
                        .any(|voice| voice.active && voice.sequence == slot)
            }
            None => false,
        };
        if done {
            self.end_sequence(slot);
        }
    }

    /// The frame routine's dirty-bit recompute (`Csm_ sub_00048C`).
    fn refresh_dirty_voices(&mut self) {
        for index in 0..self.voices.len() {
            if !self.voices[index].active {
                continue;
            }
            // Csm 0x000504 calls sub_000754 before this voice's dirty writes.
            self.step_portamento(index);
            let dirty = self.tracks[self.voices[index].track].dirty;
            if dirty & 0x01 != 0 {
                let (pitch, pitch_note) = self.pitch_and_note(index);
                self.voices[index].lfo.set_pitch(pitch, pitch_note);
                self.events.push(VoiceEvent::Retune {
                    voice: index,
                    pitch,
                });
            }
            if dirty & 0x02 != 0 {
                let (voll, volr) = self.volumes(index);
                self.events.push(VoiceEvent::Relevel {
                    voice: index,
                    voll,
                    volr,
                });
            }
            // Native Csm frame6AC follows the ordinary pitch/level/ADSR
            // writes. This walk is per audio frame, independent of Csd ticks.
            let track = self.tracks[self.voices[index].track];
            if let Some(pitch) = self.voices[index].lfo.step(
                track.lfo_depth,
                track.lfo_speed,
                track.lfo_fade,
                &mut self.csm_random,
            ) {
                self.events.push(VoiceEvent::Retune {
                    voice: index,
                    pitch,
                });
            }
        }
        for record in &mut self.tracks {
            record.dirty = 0;
        }
    }

    /// Csm sub_000754: disabled slides retain their counter; enabling a slide
    /// resumes it. The comparison is inclusive, so the last step reaches
    /// limit + 1 and writes the exact target pitch.
    fn step_portamento(&mut self, index: usize) {
        let voice = &mut self.voices[index];
        let track = &mut self.tracks[voice.track];
        let limit = if voice.zone_flags & 0x40 != 0 {
            voice.zone_portamento_time
        } else if track.flags & 0x20 != 0 {
            track.portamento_time
        } else {
            return;
        };
        if voice.portamento_counter <= limit {
            voice.portamento_counter = voice.portamento_counter.wrapping_add(1);
            track.dirty |= 0x01;
        }
    }

    // --- `Csm_` arithmetic --------------------------------------------------

    /// `Csm_ sub_000E64`. Every shift truncates toward zero, as the module's
    /// `bgez`/`addiu` bias pairs spell out.
    fn pitch_and_note(&self, index: usize) -> (u16, u8) {
        let voice = self.voices[index];
        let track = self.tracks[voice.track];
        let bend = i32::from(track.bend) * i32::from(track.bend_range)
            + i32::from(track.p8) * i32::from(track.p8_range)
            + i32::from(voice.modulation) * 12;
        let coarse_from_bend = shift_toward_zero(bend, 7);
        let fine = coarse_from_bend
            + i32::from(track.detune)
            + i32::from(track.fine_offset)
            + i32::from(voice.zone_fine)
            + i32::from(voice.random_fine)
            + i32::from(self.master_fine);
        let steps = shift_toward_zero(fine, 6);
        let note = i32::from(voice.note)
            + i32::from(voice.zone_coarse)
            + i32::from(track.transpose1)
            + i32::from(track.transpose2)
            + i32::from(self.master_coarse)
            + steps;
        let pitch_note = fold_note(note) as u8;
        let target = i32::from(pitch_from_table(note, fine));
        // Csm 0x001084..0x001200: the start pitch excludes bend, fine tune
        // and track transpose. MIPS signed DIV truncates toward zero.
        let limit = if voice.zone_flags & 0x40 != 0 {
            Some(voice.zone_portamento_time)
        } else if track.flags & 0x20 != 0 {
            Some(track.portamento_time)
        } else {
            None
        };
        if let Some(limit) = limit.filter(|limit| voice.portamento_counter <= *limit) {
            let previous_note = i32::from(voice.start_note)
                + i32::from(voice.zone_coarse)
                + i32::from(self.master_coarse);
            let previous = i32::from(PITCH_TABLE[fold_note(previous_note) as usize]);
            let remaining = i32::from(limit) + 1 - i32::from(voice.portamento_counter);
            return (
                (target - (target - previous) * remaining / (i32::from(limit) + 1)) as u16,
                pitch_note,
            );
        }
        (target as u16, pitch_note)
    }

    pub fn update_spatial(&mut self, volume: lycoris_engine::world::audio::SpatialVolume) {
        for track in &mut self.tracks {
            if track.used && track.spatial.is_some_and(|v| v.token == volume.token) {
                track.spatial = Some(volume);
                track.dirty |= 2;
            }
        }
    }

    /// Csd0x51E8 writes the matching live slot's spatial word and reverb byte.
    /// Its frame0x0330..0x0394 broadcasts controller5C only for bit7 set;
    /// an untriggered byte leaves the track send and lock intact. Already
    /// keyed VoiceRecord wet routes and split level factors remain retained.
    pub fn update_native_spatial(&mut self, volume: lycoris_engine::world::audio::SpatialVolume) {
        for sequence in self.sequences.iter().flatten() {
            // Csd FindHandle0x05BC excludes the bit31-marked incarnation.
            if sequence.stop_pending {
                continue;
            }
            for cursor in &sequence.tracks {
                let track = &mut self.tracks[cursor.record];
                if track.used && track.spatial.is_some_and(|old| old.token == volume.token) {
                    track.spatial = Some(volume);
                    track.dirty |= 2;
                    if volume.reverb & 0x80 != 0 {
                        track.reverb_lock = 1;
                        track.reverb_send = volume.reverb & 0x7f;
                    }
                }
            }
        }
    }

    /// `Csm_ sub_00126C` then the non-positional pan at `0x001660`-`0x001898`.
    fn volumes(&self, index: usize) -> (i16, i16) {
        let voice = self.voices[index];
        let track = self.tracks[voice.track];
        let mut velocity = i32::from(voice.velocity);
        if track.pressure != 0 {
            let head = (0x7f - velocity).min(0x30);
            velocity += shift_toward_zero(head * i32::from(track.pressure), 7);
        }
        velocity = match voice.zone_flags & 3 {
            1 => shift_toward_zero(velocity * (velocity + 1), 7),
            2 => shift_toward_zero(velocity * (0x80 - velocity), 7),
            _ => velocity,
        };
        let mut level = shift_toward_zero(
            velocity
                * (i32::from(voice.level_factor)
                    * i32::from(voice.art_level)
                    * i32::from(self.master_level)),
            21,
        );
        level = shift_toward_zero(
            level * (i32::from(track.volume) * i32::from(track.expression) * i32::from(track.p6)),
            21,
        );
        level = shift_toward_zero(
            level * (i32::from(track.level_a) * i32::from(track.level_b)),
            14,
        );

        // Csm_ 0x0014AC..0x0015A8: packed positional stereo bypasses
        // articulation pan/zone speaker factors and multiplies each channel
        // by the shared level / 128. Mode 0 takes magnitudes; mode 1 is mono.
        if let Some(spatial) = track.spatial {
            let mut left = i32::from(spatial.left);
            let mut right = i32::from(spatial.right);
            if self.speaker_mode == 1 {
                left = (left.abs() + right.abs()) / 2;
                right = left;
            } else if self.speaker_mode == 0 {
                left = left.abs();
                right = right.abs();
            }
            return (
                shift_toward_zero(left * level, 7).clamp(-16384, 16383) as i16,
                shift_toward_zero(right * level, 7).clamp(-16384, 16383) as i16,
            );
        }
        let pan = if track.keyboard_pan() {
            let note = i32::from(voice.note)
                + i32::from(track.transpose1)
                + i32::from(track.transpose2)
                + i32::from(self.master_coarse)
                - 28;
            (note * 2).clamp(0, 0x7f)
        } else {
            i32::from(track.pan)
        };
        let art_pan = i32::from(voice.art_pan);
        let skew = if art_pan < 0x40 {
            shift_toward_zero(pan * art_pan, 6)
        } else {
            pan + shift_toward_zero((0x80 - pan) * (art_pan - 0x40), 6)
        };
        let placed = (i32::from(track.p7) + skew - 0x40).clamp(0, 0x7f);
        if self.speaker_mode == 3 {
            // Csm_ 0x1778..0x181C: Headphones uses the original 128-entry
            // per-voice pan curve at0x5C38, with /128 instead of Stereo's /64.
            // Packed positional volumes above bypass this curve, as native.
            return (
                shift_toward_zero(
                    i32::from(HEADPHONE_PAN_TABLE[(0x7f - placed) as usize])
                        * i32::from(voice.volume_left)
                        * level,
                    7,
                )
                .min(0x3fff) as i16,
                shift_toward_zero(
                    i32::from(HEADPHONE_PAN_TABLE[placed as usize])
                        * i32::from(voice.volume_right)
                        * level,
                    7,
                )
                .min(0x3fff) as i16,
            );
        }
        // Csm_ 0x1650: ordinary Mono uses fixed90 for each speaker factor,
        // rather than retaining the Stereo pan or using its centre position.
        let (pan_left, pan_right) = if self.speaker_mode == 1 {
            (90, 90)
        } else {
            (0x7f - placed, placed)
        };
        let left = shift_toward_zero(pan_left * i32::from(voice.volume_left) * level, 6).min(0x3fff)
            as i16;
        let right = shift_toward_zero(pan_right * i32::from(voice.volume_right) * level, 6)
            .min(0x3fff) as i16;
        (left, right)
    }
}

#[cfg(test)]
#[path = "../tests/unit/sequencer/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/sequencer/native_wet.rs"]
mod native_wet_tests;

#[cfg(test)]
#[path = "../tests/unit/sequencer/native_lfo.rs"]
mod native_lfo_tests;

/// Retail Csm_ .rodata0x5C38, identical in English/Japanese releases.
/// Extraction/IOP command audit: docs/native_settings_iop_output_audit.json.
const HEADPHONE_PAN_TABLE: [u8; 128] = [
    0, 3, 6, 9, 12, 15, 18, 22, 25, 28, 31, 34, 37, 40, 43, 47, 50, 53, 56, 59, 62, 65, 68, 71, 74,
    77, 80, 83, 86, 89, 92, 95, 98, 101, 104, 106, 109, 112, 115, 118, 121, 123, 126, 129, 132,
    134, 137, 140, 142, 145, 147, 150, 152, 155, 157, 160, 162, 165, 167, 170, 172, 174, 176, 179,
    181, 183, 185, 187, 190, 192, 194, 196, 198, 200, 202, 204, 205, 207, 209, 211, 213, 214, 216,
    218, 219, 221, 222, 224, 225, 227, 228, 230, 231, 232, 234, 235, 236, 237, 238, 239, 240, 241,
    242, 243, 244, 245, 246, 247, 247, 248, 249, 250, 250, 251, 251, 252, 252, 253, 253, 253, 254,
    254, 254, 254, 254, 254, 254, 255,
];
